//! Ambience (`wmp.dll`), see `docs/re/wmp-ambience.md`.
//!
//! An 8-bit palette renderer with two 256×192 surfaces (the default
//! `Assault_Resolution`) that the host stretches to the window. Every preset is a
//! feedback loop: draw the waveform as lines, scopes or circles, warp the picture
//! through a precomputed offset map, and blur it through a lookup table that fades
//! the palette index. The palette is two gradients that crossfade between entries
//! of a fixed table.
//!
//! Arithmetic follows the x87 code at 53-bit precision (`f64`).

mod draw;
mod hi;

use draw::{Geom, INV255_F, INV256, PI_F, Surf, blur, warp};
use hi::Map;

use crate::pace::Pace;
use crate::wmp::hires::{Blur, Hi};

use crate::params::Param;
use crate::surface::Surface;
use crate::x87::{fcos, fpatan, fsin, ftol};
use crate::{MsvcRand, PlayState, Rand, TimedLevel, Visualization};

pub const PRESETS: [&str; 14] = [
    "Random",
    "Swirl",
    "Warp",
    "Anon",
    "Falloff",
    "Water",
    "Bubble",
    "Dizzy",
    "Windmill",
    "Niagara",
    "Blender",
    "X Marks the Spot",
    "Down the Drain",
    "Thingus",
];

/// The resolution table at 0x4b9b2e40, indexed by `Assault_Resolution` (default 0).
pub const RESOLUTIONS: [(i32, i32); 3] = [(256, 192), (384, 288), (512, 384)];

/// The palette table at 0x4b9b1748: two gradients per entry, `c0→c1` for indices
/// 1..=127 and `c2→c3` for 128..=254, as COLORREFs (0x00BBGGRR). Entries 0..=12
/// are the "dark" set, 13..=25 the bright set.
const PALETTES: [[u32; 4]; 26] = [
    [0x600000, 0xff9070, 0x600000, 0xffffff],
    [0x006000, 0x70ff90, 0x006000, 0xffffff],
    [0x000060, 0x7090ff, 0x000060, 0xffffff],
    [0x600060, 0xff70ff, 0x600060, 0xffffff],
    [0x606000, 0xffff70, 0x606000, 0xffffff],
    [0x006060, 0x70ffff, 0x006060, 0xffffff],
    [0x606060, 0xffffff, 0x606060, 0xffffff],
    [0x000000, 0x0000ff, 0x000000, 0xffffff],
    [0x000000, 0x00ff00, 0x000000, 0xffffff],
    [0x000000, 0xff0000, 0x000000, 0xffffff],
    [0x000000, 0xff00ff, 0x000000, 0xffffff],
    [0x000000, 0xffff00, 0x000000, 0xffffff],
    [0x000000, 0x00ffff, 0x000000, 0xffffff],
    [0x000060, 0x7090ff, 0x7090ff, 0xffffff],
    [0x006000, 0x70ff90, 0x70ff90, 0xffffff],
    [0x600000, 0xff9070, 0xff9070, 0xffffff],
    [0x600060, 0xff70ff, 0xff70ff, 0xffffff],
    [0x606000, 0xffff70, 0xffff70, 0xffffff],
    [0x006060, 0x70ffff, 0x70ffff, 0xffffff],
    [0x606060, 0xa0a0a0, 0xa0a0a0, 0xffffff],
    [0x000000, 0x0000ff, 0x0000ff, 0xffffff],
    [0x000000, 0x00ff00, 0x00ff00, 0xffffff],
    [0x000000, 0xff0000, 0xff0000, 0xffffff],
    [0x000000, 0xff00ff, 0xff00ff, 0xffffff],
    [0x000000, 0xffff00, 0xffff00, 0xffffff],
    [0x000000, 0x00ffff, 0x00ffff, 0xffffff],
];

/// What `tbl[0]` and `tbl[255]` hold: the constructor never writes them. Under the
/// reference harness the heap byte there is 0x2f; on a real system it is whatever
/// the allocation held before.
pub const UNINIT_TABLE_BYTE: u8 = 0x2f;

/// The audio a frame reads.
struct Audio {
    freq: [u8; 1024],
    /// Channel 0, then channel 1 (channel 0 again unless `MediaInfo` said stereo).
    wave: [[u8; 1024]; 2],
}

pub struct Ambience {
    /// +0x6a8: `SetCurrentPreset`, 0 is Random.
    preset: i32,
    /// +0x6ac: `MediaInfo` channel count; only 2 reads channel 1.
    channels: i32,
    rng: MsvcRand,
    /// What the hooked `time()` returns: Random seeds `rand()` with it.
    time: u32,
    g: Geom,
    /// +0xc64 and +0xc68: the picture and the scratch surface.
    a: Surf,
    b: Surf,
    /// +0xc7c: blur table, `ring[sum of 5 pixels]`.
    ring: [u8; 0x500],
    /// +0x117c: fade table, applied to edges and through `ring`.
    tbl: [u8; 256],
    /// +0x1545: Dizzy's copy of a stronger fade table.
    tbl2: [u8; 256],
    /// +0x127c, +0x127d: the beat detector's decaying peaks.
    beat_peak: [u8; 2],
    /// +0x1280, +0x1284: the second detector's history of bass sums.
    hist: [i32; 80],
    hist_idx: usize,
    /// +0x13c4, +0x13c8, +0x13cc: Random's frame counter, duration and preset.
    rnd_count: i32,
    rnd_len: i32,
    rnd_preset: i32,
    /// +0x7f0: frames of fading out left after playback stops.
    stop_frames: i32,
    // Palette fade, +0x800..+0x838.
    /// The palette indices 0..=255 as RGB.
    pal: [[u8; 3]; 256],
    /// +0x800: the blended gradient ends while fading.
    blended: [u32; 4],
    /// +0x824 (by value): where the fade started.
    from: [u32; 4],
    /// +0x820: the table entry being faded to.
    to: usize,
    /// +0x828, +0x82c, +0x830.
    t: f32,
    dt: f32,
    fading: bool,
    /// +0x834, +0x838: frames until the next palette change, and the set in use.
    pal_count: i32,
    pal_base: i32,
    /// The current preset's warp maps.
    maps: [Vec<i32>; 2],
    /// Per-preset state: the toggles at +0x1420, +0x149c, +0x14c8, +0x1544,
    /// +0x169c, +0x16f8, +0x174c, +0x1784.
    flag: bool,
    /// Windmill +0x1670, X Marks +0x1750, Drain +0x177c, Thingus +0x17b4.
    angle: f32,
    /// Niagara +0x16a0, +0x16a4.
    fall_stage: i32,
    fall_pos: i32,
    /// Drain +0x1780, +0x1788.
    drain_scale: f32,
    drain_grid: i32,
    out: Surface,
    uninit: u8,
    /// The surfaces are created, and the preset initialised again, on the first
    /// `Render` (0x4b8bc658).
    created: bool,
    /// Enhanced mode (see `hi`): the switch, the window's size, the geometry of the
    /// resolution setting (scales are measured against it), the mode when the
    /// surfaces are native, the native maps and the blur.
    enhanced: bool,
    window: (usize, usize),
    reference: Geom,
    hi: Option<Hi>,
    fmaps: [crate::record::Map; 2],
    blur: Blur,
    /// Enhanced mode records for the GPU (`record`): asked for, and doing it (the
    /// surfaces are then empty).
    record: bool,
    rec: Option<crate::record::Recorder>,
    /// Smooth motion ([`Visualization::set_step`]): the frames run once a frame of
    /// time; renders between show the picture flowed on along the latest frame's
    /// warp (`hi`).
    pace: Pace,
    flow_map: Option<usize>,
    /// The current preset's numbers as set in a panel (`params`), by index; `None`
    /// keeps the original's. Cleared by `set_preset`.
    edits: Vec<Option<f64>>,
}

impl Default for Ambience {
    fn default() -> Self {
        Self::new()
    }
}

/// `a + trunc((b - a) * t)` per byte (0x4b723888).
pub(crate) fn blend(a: u32, b: u32, t: f32) -> u32 {
    let mut r = 0;
    for sh in [0, 8, 16] {
        let (x, y) = ((a >> sh) & 0xff, (b >> sh) & 0xff);
        let d = y as i32 - x as i32;
        let v = (x as u8).wrapping_add(ftol(d as f64 * t as f64) as u8);
        r |= (v as u32) << sh;
    }
    r
}

impl Ambience {
    pub fn new() -> Self {
        Self::with_resolution(0)
    }

    /// `index` into [`RESOLUTIONS`], the `Assault_Resolution` setting.
    pub fn with_resolution(index: usize) -> Self {
        let (w, h) = RESOLUTIONS[index];
        let mut s = Self {
            preset: 0,
            channels: 0,
            rng: MsvcRand::new(),
            time: 0,
            g: Geom::new(w, h),
            a: Surf::new(w, h),
            b: Surf::new(w, h),
            ring: [0; 0x500],
            tbl: [0; 256],
            tbl2: [0; 256],
            beat_peak: [0xff; 2],
            hist: [0; 80],
            hist_idx: 0,
            rnd_count: 0,
            rnd_len: 0,
            rnd_preset: 1,
            stop_frames: 300,
            pal: [[0; 3]; 256],
            blended: [0; 4],
            from: PALETTES[0],
            to: 0,
            t: 0.0,
            dt: 0.0,
            fading: false,
            pal_count: 200,
            pal_base: 0,
            maps: [Vec::new(), Vec::new()],
            flag: false,
            angle: 0.0,
            fall_stage: 0,
            fall_pos: 0,
            drain_scale: 0.0,
            drain_grid: 0,
            out: Surface::new(w as usize, h as usize),
            uninit: UNINIT_TABLE_BYTE,
            created: false,
            enhanced: false,
            window: (0, 0),
            reference: Geom::new(w, h),
            hi: None,
            fmaps: Default::default(),
            blur: Blur::default(),
            record: false,
            rec: None,
            pace: Pace::default(),
            flow_map: None,
            edits: Vec::new(),
        };
        s.set_uninit_table_byte(UNINIT_TABLE_BYTE);
        // Constructor: palette from entry 0, a gentle fade table.
        s.build_palette(PALETTES[0]);
        s.set_table(1, 0xfe, 1);
        s.build_ring(false);
        s
    }

    /// Starts `rand()` at `state` instead of a fresh thread's 1.
    pub fn with_rand_state(state: u32) -> Self {
        let mut s = Self::new();
        s.rng = MsvcRand::with_seed(state);
        s
    }

    /// The value `time()` returns, which Random passes to `srand`.
    pub fn set_time(&mut self, t: u32) {
        self.time = t;
    }

    /// Sets the never-initialised `tbl[0]` and `tbl[255]`.
    pub fn set_uninit_table_byte(&mut self, v: u8) {
        self.uninit = v;
        self.tbl[0] = v;
        self.tbl[255] = v;
    }

    pub fn media_info(&mut self, channels: i32) {
        self.channels = channels;
    }

    /// 0x4b63a554: 0..=13; initialises the preset at once.
    pub fn set_preset(&mut self, preset: i32) -> bool {
        if !(0..14).contains(&preset) {
            return false;
        }
        self.preset = preset;
        self.edits.clear();
        self.init(preset);
        true
    }

    /// A preset's numbers, as a panel shows them, with the original's values for
    /// geometry `g`. Random's presets are the original's (it has none of its own).
    fn knobs(preset: i32, g: &Geom) -> Vec<(Param, f64)> {
        use crate::params::Kind::*;
        let fade = |id: &str, label: &str, v: i32| (Param::new(id, label, "Fade", Int { min: 0, max: 255 }), v as f64);
        let ring = |v: bool| (Param::new("blur_fades", "Blur fades too", "Fade", Bool), v as u8 as f64);
        let turn = |label: &str, v: f64| (Param::new("turn", label, "Warp", Float { min: -0.3, max: 0.3 }), v);
        let pull = |id: &str, label: &str, v: f64| (Param::new(id, label, "Warp", Float { min: -0.3, max: 0.3 }), v);
        let small = if g.w > 500 { 0.005 } else { 0.01 };
        match preset {
            1 => vec![
                fade("fade", "Dark half", 4),
                fade("fade2", "Bright half", 2),
                ring(true),
                turn("Turn", 0.07),
                (Param::new("pull", "Pull", "Warp", Float { min: -4.0, max: 4.0 }), 1.0),
            ],
            2 => vec![fade("fade", "Step", 1), ring(false), turn("Turn", -0.07), pull("pull", "Pull (× width)", 0.05)],
            3 => {
                vec![fade("fade", "Step", 2), ring(true), turn("Turn (±)", 0.04), pull("pull", "Pull (× width)", 0.05)]
            }
            4 => vec![fade("fade", "Step", 2), ring(true), turn("Turn", -0.05), pull("pull", "Pull (× width)", -0.01)],
            5 => {
                vec![fade("fade", "Step", 1), ring(true), turn("Pull", -0.005), pull("band", "Ripple (× height)", 0.1)]
            }
            6 => vec![fade("fade", "Step", 2), ring(true), turn("Strength", 0.0)],
            7 => vec![fade("fade", "Step", 1), fade("fade2", "Dizzy's step", 8), ring(true), turn("Twist (±)", 0.05)],
            8 => vec![fade("fade", "Step", 3), ring(true), turn("Turn", -0.03), pull("pull", "Pull (× width)", 0.04)],
            9 => vec![
                fade("fade", "Step", 5),
                ring(false),
                (Param::new("fall", "Fall (× height)", "Warp", Float { min: 0.0, max: 0.2 }), 0.025),
                (Param::new("spread", "Spread (× height)", "Warp", Float { min: 0.0, max: 0.3 }), 0.06),
            ],
            10 => {
                vec![fade("fade", "Step", 2), ring(true), turn("Turn (±)", 0.08), pull("band", "Ring (× height)", 0.1)]
            }
            11 => {
                vec![fade("fade", "Step", 2), ring(true), turn("Turn (±)", 0.03), pull("pull", "Pull (× width)", 0.01)]
            }
            12 => {
                vec![fade("fade", "Step", 255), ring(false), turn("Turn", 0.02), pull("pull", "Pull (× width)", -small)]
            }
            13 => vec![
                fade("fade", "Step", 1),
                ring(true),
                turn("Turn", 0.2),
                (Param::new("radius", "Radius (× width)", "Warp", Float { min: 0.0, max: 0.5 }), 0.125),
            ],
            _ => Vec::new(),
        }
    }

    /// Knob `i` of `preset`: as edited for the selected preset, else the original's.
    fn knob(&self, preset: i32, i: usize, g: &Geom) -> f64 {
        match self.edits.get(i).copied().flatten() {
            Some(v) if preset == self.preset => v,
            _ => Self::knobs(preset, g)[i].1,
        }
    }

    // --- palette --------------------------------------------------------------

    /// 0x4b7211ae: indices 1..=127 run `c0→c1`, 128..=254 `c2→c3`.
    fn build_palette(&mut self, c: [u32; 4]) {
        const K: f32 = 1.0 / 127.0;
        for pass in 0..2 {
            let (from, to) = (c[2 * pass], c[2 * pass + 1]);
            let byte = |v: u32, sh: u32| ((v >> sh) & 0xff) as i32;
            let d: [f64; 3] = [0, 8, 16].map(|sh| (byte(to, sh) - byte(from, sh)) as f64 * K as f64);
            for i in 0..127 {
                let e = &mut self.pal[1 + pass * 127 + i];
                for (ch, sh) in [0, 8, 16].into_iter().enumerate() {
                    e[ch] = (byte(from, sh) as u8).wrapping_add(ftol(i as f64 * d[ch]) as u8);
                }
            }
        }
    }

    /// 0x4b72131d.
    fn pal_start(&mut self, to: usize, frames: i32) {
        self.from = if self.fading { self.blended } else { PALETTES[self.to] };
        self.t = 0.0;
        self.to = to;
        self.fading = true;
        self.dt = (1.0 / frames as f64) as f32;
    }

    /// 0x4b72390c: one frame of the fade.
    fn pal_step(&mut self) {
        let sum = self.dt as f64 + self.t as f64;
        self.t = sum as f32;
        if sum < 1.0 {
            let to = PALETTES[self.to];
            for k in [0, 2, 1, 3] {
                self.blended[k] = blend(self.from[k], to[k], self.t);
            }
            self.build_palette(self.blended);
        } else {
            self.t = 1.0;
            self.fading = false;
            self.build_palette(PALETTES[self.to]);
        }
    }

    /// 0x4b722e8c: every 100..600 frames, or at once when the set changes, fade
    /// to a random entry of the set starting at `base`.
    fn pal_choose(&mut self, n: i32, base: i32) {
        if self.pal_base == base {
            if self.fading {
                return;
            }
            self.pal_count -= 1;
            if self.pal_count > 0 {
                return;
            }
        }
        self.pal_count = self.rng.rand() % 500 + 100;
        let frames = if self.pal_base == base { self.rng.rand() % 800 + 200 } else { 200 };
        let idx = self.rng.rand() % n + base;
        self.pal_start(idx as usize, frames);
        self.pal_base = base;
    }

    // --- tables ---------------------------------------------------------------

    /// 0x4b639a4f: `tbl[i] = max(1, i - dec)` for `lo..=hi`.
    fn set_table(&mut self, lo: i32, hi: i32, dec: i32) {
        for i in lo..=hi {
            self.tbl[i as usize] = if i - dec < 1 { 1 } else { (i - dec) as u8 };
        }
    }

    /// 0x4b6399f9: `ring[s] = tbl[s / 5]` (or `s / 5`), kept in 1..=254.
    fn build_ring(&mut self, through_table: bool) {
        for i in 0..0x500 {
            let mut v = (i / 5) as u8;
            if through_table {
                v = self.tbl[v as usize];
            }
            if v == 0 {
                v = 1;
            }
            if v == 0xff {
                v = 0xfe;
            }
            self.ring[i] = v;
        }
    }

    // --- detectors ------------------------------------------------------------

    /// 0x4b722ebe: bins 1 and 2 against slowly decaying peaks.
    fn beat(&mut self, a: &Audio) -> bool {
        let [mut p, mut q] = self.beat_peak;
        if p > 200 {
            p -= 1;
        }
        if q > 170 {
            q -= 1;
        }
        let (f1, f2) = (a.freq[1], a.freq[2]);
        let p2 = p.max(f1);
        let q2 = q.max(f2);
        if p2 == f1 && q2 == f2 {
            self.beat_peak = [p2.wrapping_add(10), q2.wrapping_add(10)];
            true
        } else {
            self.beat_peak = [p2, q2];
            false
        }
    }

    /// 0x4b8b90c4: the sum of bins 1..=16 beats more than 60 of the last 80.
    fn loud(&mut self, a: &Audio) -> bool {
        let sum: i32 = a.freq[1..=16].iter().map(|&v| v as i32).sum();
        let mut count = 0;
        let mut hit = false;
        for &h in &self.hist {
            if sum > h {
                count += 1;
                if count > 60 {
                    hit = true;
                    break;
                }
            }
        }
        self.hist[self.hist_idx] = sum;
        self.hist_idx = (self.hist_idx + 1) % 80;
        hit
    }

    // --- shapes ---------------------------------------------------------------

    /// 0x4b7237d2: a waveform from `x0` to `x1` around row `y`.
    fn scope(&mut self, y: i32, x0: i32, x1: i32, amp: i32, c: u8, wave: &[u8; 1024]) {
        if self.hi.is_some() {
            return self.scope_hi(y, x0, x1, amp, c, wave);
        }
        let ampf = (amp as f64 * INV256) as f32 as f64;
        let base = y - (amp >> 1);
        let mut prev_y = ftol(wave[0] as f64 * ampf) + base;
        if self.g.w <= 256 {
            let step = (256.0 / (x1 - x0) as f64 * INV256) as f32;
            let mut acc = 0f32;
            for x in x0 + 1..x1 {
                let s = step as f64 + acc as f64;
                acc = s as f32;
                let idx = -ftol(s * -256.0);
                let v = ftol(wave[idx as usize] as f64 * ampf) + base;
                self.a.line(x - 1, prev_y, x, v, c);
                prev_y = v;
            }
        } else {
            let span = (x1 - x0) as f32 as f64;
            let mut prev_x = x0;
            for (i, &smp) in wave.iter().enumerate().take(256).skip(1) {
                let x = ftol(i as f64 * INV256 * span) + x0;
                let v = ftol(smp as f64 * ampf) + base;
                self.a.line(prev_x, prev_y, x, v, c);
                (prev_x, prev_y) = (x, v);
            }
        }
    }

    /// 0x4b8b9d62: both channels as a circle of radius `base..amp`, coloured
    /// `cbase..=ctop` by level; alternate samples are dots and spokes unless
    /// `spokes` makes them all spokes.
    fn polar(&mut self, a: &Audio, amp: i32, base: i32, cbase: u8, ctop: u8, spokes: bool) {
        if self.hi.is_some() {
            return self.polar_hi(a, amp, base, cbase, ctop, spokes);
        }
        let (cx, cy) = (self.g.cx, self.g.cy);
        let ar = (amp - base) as f32 as f64;
        let cr = (ctop as i32 - cbase as i32 + 1) as f32 as f64;
        let mut dot = true;
        for i in 1..256 {
            let th = i as f64 * INV256 * PI_F as f64;
            let frac = a.wave[0][i - 1] as f64 * INV256;
            let col = cbase.wrapping_add(ftol(cr * frac) as u8);
            let rad = (ftol(ar * frac) + base) as f64;
            let cs = fcos(th).to_f64();
            let sin = fsin(th);
            let sn = sin.to_f64();
            let x = ftol(cs * rad) + cx;
            let y = ftol(sin.fmul(rad)) + cy;
            self.dot_or_spoke(dot && !spokes, x, y, col);

            let frac = a.wave[1][i - 1] as f64 * INV256;
            let col = cbase.wrapping_add(ftol(cr * frac) as u8);
            let rad = (ftol(ar * frac) + base) as f64;
            let x = ftol(cs * rad) + cx;
            let y = cy - ftol(sn * rad);
            self.dot_or_spoke(dot && !spokes, x, y, col);
            dot = !dot;
        }
    }

    fn dot_or_spoke(&mut self, dot: bool, x: i32, y: i32, col: u8) {
        if dot {
            self.a.put(x, y, col);
        } else {
            self.a.cline(self.g.cx, self.g.cy, x, y, col);
        }
    }

    /// 0x4b722fda: both channels as a closed curve of radius `off + R·level`,
    /// coloured `c0..c1` by level.
    fn curve(&mut self, a: &Audio, big_r: i32, off: i32, c0: u8, c1: u8) {
        if self.hi.is_some() {
            return self.curve_hi(a, big_r, off, c0, c1);
        }
        let (cx, cy) = (self.g.cx, self.g.cy);
        let rf = big_r as f32 as f64;
        let span = c1.wrapping_sub(c0) as f64;
        let (mut p0, mut p1) = ((0, 0), (0, 0));
        for i in 1..256 {
            let th = i as f64 * INV256 * PI_F as f64;
            let frac = (a.wave[0][i - 1] as f64 * INV256) as f32 as f64;
            let rad = (ftol(rf * frac) + off) as f64;
            let cs = fcos(th).to_f64();
            let x = ftol(cs * rad) + cx;
            let sin = fsin(th);
            let sn = sin.to_f64();
            let y = ftol(sin.fmul(rad)) + cy;
            if i != 1 {
                let col = c0.wrapping_add(ftol(span * frac) as u8);
                self.a.cline(p0.0, p0.1, x, y, col);
            }
            p0 = (x, y);

            let frac = a.wave[1][i - 1] as f64 * INV256;
            let rad = (ftol(rf * frac) + off) as f64;
            let x = ftol(cs * rad) + cx;
            let y = cy - ftol(sn * rad);
            if i != 1 {
                let col = c0.wrapping_add(ftol(span * frac) as u8);
                self.a.cline(p1.0, p1.1, x, y, col);
            }
            p1 = (x, y);
        }
    }

    /// 0x4b8b9f5d: a waveform along the segment, displaced across it.
    #[allow(clippy::too_many_arguments)]
    fn drip(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, amp: i32, col: u8, wave: &[u8; 1024]) {
        if self.hi.is_some() {
            let p = |v: i32| v as f64 + 0.5;
            return self.drip_hi((p(x0), p(y0)), (p(x1), p(y1)), amp, col, wave);
        }
        let (dxi, dyi) = (x1 - x0, y1 - y0);
        let (dx, dy) = (dxi as f64, dyi as f64);
        let th = fpatan(dy, dx).fadd(1.5707950592041016);
        let c = fcos(th).to_f32() as f64;
        let s = fsin(th).to_f32() as f64;
        let half = amp >> 1;
        let lh = ((dxi * dxi + dyi * dyi) as f64).sqrt() * 0.5;
        let step = (INV256 * lh) / lh;
        let ampf = amp as f32 as f64;
        let level = |v: u8| ftol(v as f64 * INV255_F as f64 * ampf) - half;
        let v0 = level(wave[0]) as f64;
        let mut px = ftol(c * v0) - ftol(dx * 0.0) + x0;
        let mut py = ftol(s * v0) - ftol(dy * 0.0) + y0;
        let mut t = step;
        for &smp in &wave[1..256] {
            let v = level(smp) as f64;
            let nx = ftol(c * v) + x0 + ftol(dx * t);
            let ny = ftol(s * v) + y0 + ftol(dy * t);
            self.a.cline(px, py, nx, ny, col);
            t += step;
            (px, py) = (nx, ny);
        }
    }

    /// 0x4b8ba8e5: `drip` across a diameter of length `len` at angle `ang`.
    #[allow(clippy::too_many_arguments)]
    fn fan(&mut self, ang: f32, len: i32, cx: i32, cy: i32, amp: i32, col: u8, wave: &[u8; 1024]) {
        if self.hi.is_some() {
            return self.fan_hi(ang as f64, len as f64, cx as f64 + 0.5, cy as f64 + 0.5, amp, col, wave);
        }
        let opp = ang as f64 + PI_F as f64;
        let half = (len >> 1) as f64;
        let y1 = ftol(fsin(opp).fmul(half)) + cy;
        let x1 = ftol(fcos(opp).fmul(half)) + cx;
        let y0 = ftol(fsin(ang as f64).fmul(half)) + cy;
        let x0 = ftol(fcos(ang as f64).fmul(half)) + cx;
        self.drip(x0, y0, x1, y1, amp, col, wave);
    }

    /// Windmill, X Marks the Spot, Thingus: `w·h·q` random plus-shaped sparks.
    fn sparks(&mut self, q: f64) {
        if self.hi.is_some() {
            return self.sparks_hi(q);
        }
        let Geom { w, h, cx, cy, .. } = self.g;
        let n = || ftol((w * h) as f64 * q);
        let mut k = 0;
        while k < n() {
            let dx = self.rng.rand() % (w - 2) - cx;
            let dy = self.rng.rand() % (h - 2) - cy;
            let rx = self.rng.rand() % 10;
            let x = ftol(rx as f64 * 0.1 * dx as f64) + cx;
            let ry = self.rng.rand() % 10;
            let y = ftol(ry as f64 * 0.1 * dy as f64) + cy;
            self.a.put(x - 1, y, 0xb4);
            self.a.put(x, y - 1, 0xb4);
            self.a.put(x, y + 1, 0xb4);
            self.a.put(x + 1, y, 0xb4);
            self.a.put(x, y, 0xfe);
            k += 1;
        }
    }

    // --- surface steps --------------------------------------------------------

    fn swap(&mut self) {
        std::mem::swap(&mut self.a, &mut self.b);
    }

    /// Warp A into B with map `m`, then swap.
    fn warp_swap(&mut self, m: usize) {
        if let Some(hi) = self.hi {
            return self.warp_hi(m, hi);
        }
        warp(&self.a, &mut self.b, &self.maps[m]);
        self.swap();
    }

    /// Blur A into B, then swap.
    fn blur_swap(&mut self) {
        if let Some(hi) = self.hi {
            return self.blur_hi(hi);
        }
        blur(&self.a, &mut self.b, &self.ring);
        self.swap();
    }

    fn border(&mut self) {
        let t = self.tbl;
        self.border_lut(&t);
    }

    // --- presets --------------------------------------------------------------

    /// 0x4b639736: what `SetCurrentPreset` and Random's switch run.
    fn init(&mut self, preset: i32) {
        // Map parameters are scales: from the reference geometry when enhanced.
        let g = self.sg();
        let w = g.w as f64;
        let h = g.h as f64;
        // The preset's numbers (`knobs`): the original's unless edited. Scales are
        // cast through f32 as the original's constants are.
        let k = |i: usize| self.knob(preset, i, &g);
        let dec = |i: usize| k(i) as i32;
        let f = |i: usize| k(i) as f32;
        let wf = |i: usize| (w * (k(i) as f32) as f64) as f32;
        match preset {
            0 => {
                self.rng.srand(self.time);
                self.rnd_count = self.rnd_len + 1;
            }
            1 => {
                let (d0, d1, r, a, b) = (dec(0), dec(1), k(2) != 0.0, f(3), f(4));
                self.set_table(1, 0x7f, d0);
                self.set_table(0x80, 0xfe, d1);
                self.build_ring(r);
                self.set_map(0, Map::M1(a, b));
            }
            2 | 4 | 8 => {
                let (d, r, a, b) = (dec(0), k(1) != 0.0, f(2), wf(3));
                self.set_table(1, 0xfe, d);
                self.build_ring(r);
                self.set_map(0, if preset == 4 { Map::M3(a, b) } else { Map::M2(a, b) });
                if preset == 8 {
                    self.angle = 0.0;
                }
            }
            3 | 11 => {
                let (d, r, a, b) = (dec(0), k(1) != 0.0, f(2), wf(3));
                self.set_table(1, 0xfe, d);
                self.build_ring(r);
                self.set_map(0, Map::M2(a, b));
                self.set_map(1, Map::M2(-a, b));
                self.flag = true;
                if preset == 11 {
                    self.angle = f32::from_bits(0x3f490fd0);
                }
            }
            5 => {
                let (d, r, a) = (dec(0), k(1) != 0.0, f(2));
                let b = (h * (k(3) as f32) as f64) as f32;
                self.set_table(1, 0xfe, d);
                self.build_ring(r);
                self.set_map(0, Map::M4(a, b));
                self.flag = true;
            }
            6 => {
                let (d, r, a) = (dec(0), k(1) != 0.0, f(2));
                self.set_table(1, 0xfe, d);
                self.build_ring(r);
                self.set_map(0, Map::M5(a));
                self.flag = true;
            }
            7 => {
                let (d, d2, r, a) = (dec(0), dec(1), k(2) != 0.0, f(3));
                self.set_table(1, 0xfe, d2);
                self.tbl2 = self.tbl;
                self.set_table(1, 0xfe, d);
                self.build_ring(r);
                self.set_map(0, Map::M6(-a));
                self.set_map(1, Map::M6(a));
                self.flag = true;
            }
            9 => {
                let (d, r) = (dec(0), k(1) != 0.0);
                let (pb, pa) = (ftol(h * k(2)), ftol(k(3) * h));
                self.set_table(1, 0xfe, d);
                self.build_ring(r);
                self.set_map(0, Map::M7(pb, pa));
                self.fall_stage = 0;
                self.fall_pos = 0;
                self.flag = true;
            }
            10 => {
                let (d, r, a) = (dec(0), k(1) != 0.0, f(2));
                let n = ftol(h * (k(3) as f32) as f64);
                self.set_table(1, 0xfe, d);
                self.build_ring(r);
                self.set_map(0, Map::M8(-a, 1.0, n));
                self.set_map(1, Map::M8(a, 1.0, n));
                self.flag = true;
            }
            12 => {
                let (d, r, a, b) = (dec(0), k(1) != 0.0, f(2), wf(3));
                self.set_table(1, 0xfe, d);
                self.build_ring(r);
                self.set_map(0, Map::M2(a, b));
                self.drain_grid = 0;
                self.angle = 0.0;
                self.drain_scale = 0.75;
                self.flag = true;
            }
            13 => {
                let (d, r, a) = (dec(0), k(1) != 0.0, f(2));
                // The original's eighth is a shift.
                let b = if k(3) == 0.125 { (g.w >> 3) as f32 } else { (w * k(3)) as f32 };
                self.set_table(1, 0xfe, d);
                self.build_ring(r);
                self.angle = f32::from_bits(0x3f490fd0);
                self.set_map(0, Map::M9(a, b));
            }
            _ => {}
        }
    }

    /// 0x4b8bc799.
    fn random(&mut self, a: &Audio) {
        self.rnd_count += 1;
        if self.rnd_count >= self.rnd_len {
            self.rnd_count = 0;
            let old = self.rnd_preset;
            while self.rnd_preset == old {
                self.rnd_preset = self.rng.rand() % 13 + 1;
            }
            self.rnd_len = self.rng.rand() % 1100 + 400;
            self.init(self.rnd_preset);
        }
        self.run(self.rnd_preset, a);
    }

    fn run(&mut self, preset: i32, a: &Audio) {
        let Geom { w, h, cx, cy, .. } = self.g;
        // Sizes that set a scale (amplitudes, radii, offsets) come from `s`, positions
        // from the surface (they are the same unless enhanced). `cy - (scy >> 1)` is
        // the original's `cy >> 1`: cy is even at every resolution.
        let Geom { cy: scy, cx: scx, .. } = self.sg();
        match preset {
            0 => self.random(a),
            // Swirl (0x4b8ba965).
            1 => {
                self.pal_choose(13, 0);
                if self.beat(a) {
                    self.fill(0xfe);
                    self.frame(0x7f);
                }
                self.warp_swap(0);
                self.polar(a, scx - (scx >> 2), scx >> 2, 1, 0x7f, false);
                self.blur_swap();
                self.border();
                self.scope(cy - (scy >> 1), 3, w - 4, scy >> 2, 0x7f, &a.wave[0]);
                self.scope(cy + (scy >> 1), 3, w - 4, scy >> 2, 0x7f, &a.wave[1]);
            }
            // Warp (0x4b8bab15).
            2 => {
                self.pal_choose(13, 13);
                let r = scy >> 3;
                if self.beat(a) {
                    for off in [2, 4, 6] {
                        self.curve(a, r, r - off, 0xc8, 0xfe);
                    }
                }
                self.curve(a, r, r, 1, 0xfe);
                self.warp_swap(0);
                self.blur_swap();
                for (x, y) in [(cx, cy), (cx - 1, cy), (cx - 1, cy - 1), (cx, cy - 1)] {
                    self.put(x, y, 1);
                }
                self.border();
            }
            // Anon (0x4b8bacbc).
            3 => {
                self.pal_choose(13, 13);
                self.polar(a, scy >> 1, 0, 1, 0xfe, false);
                self.warp_swap(if self.flag { 1 } else { 0 });
                self.scope(cy, 3, w - 4, scy >> 1, 0xfe, &a.wave[0]);
                if self.beat(a) {
                    self.scope(cy + 2, 3, w - 4, scy >> 1, 0xfe, &a.wave[0]);
                    self.scope(cy - 2, 3, w - 4, scy >> 1, 0xfe, &a.wave[0]);
                    self.flag = !self.flag;
                }
                self.blur_swap();
                self.border();
            }
            // Falloff (0x4b8bae3c).
            4 => {
                self.pal_choose(13, 13);
                self.warp_swap(0);
                if self.loud(a) {
                    self.scope(cy, 3, w - 4, scy, 0xfe, &a.wave[0]);
                }
                if self.beat(a) {
                    self.scope(cy + 2, 3, w - 4, scy, 0xfe, &a.wave[0]);
                    self.scope(cy - 2, 3, w - 4, scy, 0xfe, &a.wave[0]);
                }
                self.blur_swap();
                self.line(0, 0, w - 1, 0, 0xfe);
                self.line(0, h - 1, w - 1, h - 1, 0xfe);
                for x in [0, 1, 2, w - 1, w - 2, w - 3] {
                    self.line(x, 0, x, h - 1, 0xfe);
                }
            }
            // Water (0x4b7231fa).
            5 => {
                self.pal_choose(13, if self.flag { 13 } else { 0 });
                if self.beat(a) && !self.fading {
                    let was = self.flag;
                    if self.rng.rand() % (if was { 4 } else { 2 }) == 0 {
                        self.flag = !was;
                        self.fill(0xfe);
                    }
                }
                let c = if self.flag { 0xfe } else { 0x7f };
                self.scope(cy, 3, w - 4, scy >> 2, c, &a.wave[0]);
                self.curve(a, scy - 1, 0, 0x7f, 0x7f);
                self.warp_swap(0);
                self.blur_swap();
                self.border();
            }
            // Bubble (0x4b8bb05f).
            6 => {
                self.pal_choose(13, if self.flag { 13 } else { 0 });
                if self.beat(a) && !self.fading {
                    let was = self.flag;
                    if self.rng.rand() % (was as i32 + 1) == 0 {
                        self.flag = !was;
                    }
                }
                self.curve(a, (scy >> 1) - (scy >> 3), 0, 0xfe, 0xfe);
                self.curve(a, scy >> 3, 0, 1, 1);
                self.warp_swap(0);
                self.blur_swap();
                self.frame(1);
            }
            // Dizzy (0x4b8bb1e5).
            7 => {
                self.pal_choose(13, 13);
                if self.beat(a) {
                    self.flag = !self.flag;
                    self.line(0, 0, w - 1, 0, 0xfe);
                    self.line(0, h - 1, w - 1, h - 1, 0xfe);
                }
                let t2 = self.tbl2;
                self.border_lut(&t2);
                self.scope(cy - (scy >> 1), 3, w - 4, scy - 2, 0xfe, &a.wave[0]);
                self.scope(cy + (scy >> 1), 3, w - 4, scy - 2, 0xfe, &a.wave[1]);
                self.polar(a, scy >> 2, 0, 1, 0xfe, false);
                self.warp_swap(if self.flag { 0 } else { 1 });
                self.blur_swap();
            }
            // Windmill (0x4b8bb382).
            8 => {
                self.pal_choose(13, 13);
                if self.beat(a) {
                    if !self.fading && self.rng.rand() % 8 == 0 {
                        self.fill(0xfe);
                    }
                    self.sparks(0.001);
                }
                let ang = self.angle;
                self.fan(ang, w, cx, cy - (scy >> 2), scy >> 1, 0xfe, &a.wave[0]);
                self.fan(ang, w, cx, cy + (scy >> 2), scy >> 1, 0xfe, &a.wave[1]);
                self.angle = (self.angle as f64 + 0.005f32 as f64) as f32;
                self.warp_swap(0);
                self.blur_swap();
                self.frame(1);
            }
            9 => self.niagara(a),
            // Blender (0x4b8bbace).
            10 => {
                self.pal_choose(13, 13);
                if self.beat(a) {
                    self.flag = !self.flag;
                }
                self.blur_swap();
                self.warp_swap(if self.flag { 0 } else { 1 });
                for y in [cy - 1, cy, cy + 1] {
                    self.scope(y, 3, w - 4, scy >> 1, 0xfe, &a.wave[0]);
                }
            }
            // X Marks the Spot (0x4b8bbc0c).
            11 => {
                self.pal_choose(13, 13);
                if self.beat(a) {
                    if self.rng.rand() % 20 == 0 {
                        self.fill(0xfe);
                    }
                    if self.rng.rand() % 5 == 0 {
                        self.flag = !self.flag;
                    }
                    if self.rng.rand() % 5 == 0 {
                        self.sparks(0.004);
                    }
                }
                self.blur_swap();
                let d = 0.01f32 as f64;
                if self.flag {
                    self.warp_swap(1);
                    self.angle = (self.angle as f64 + d) as f32;
                } else {
                    self.warp_swap(0);
                    self.angle = (self.angle as f64 - d) as f32;
                }
                if self.loud(a) {
                    let ang = self.angle;
                    self.fan(ang, w, cx, cy, scy >> 1, 0xfe, &a.wave[0]);
                    let ang2 = (ang as f64 + 1.5707950592041016) as f32;
                    self.fan(ang2, w, cx, cy, scy >> 1, 0xfe, &a.wave[1]);
                }
                self.frame(1);
            }
            12 => self.drain(a),
            // Thingus (0x4b8bc324).
            13 => {
                self.pal_choose(13, 13);
                if self.beat(a) {
                    if self.rng.rand() % 15 == 0 {
                        self.fill(0xfe);
                    }
                    self.sparks(0.004);
                }
                self.blur_swap();
                self.warp_swap(0);
                self.angle = (self.angle as f64 - 0.03f32 as f64) as f32;
                if self.loud(a) {
                    let ang = self.angle;
                    self.fan(ang, w, cx, cy, scy >> 1, 0xfe, &a.wave[0]);
                    let ang2 = (ang as f64 + 1.5707950592041016) as f32;
                    self.fan(ang2, w, cx, cy, scy >> 1, 0xfe, &a.wave[1]);
                }
                self.frame(1);
            }
            _ => {}
        }
    }

    /// Niagara (0x4b8bb6af).
    fn niagara(&mut self, a: &Audio) {
        let Geom { w, h, .. } = self.g;
        let s = self.sg();
        self.pal_choose(13, if self.flag { 13 } else { 0 });
        let bottom = h - 1;
        let amp = (s.w >> 3) + 1;
        // Random positions from the original's draws, spread over the surface.
        let (fx, fy) = (w as f64 / s.w as f64, h as f64 / s.h as f64);
        let (d, e) = match self.fall_stage {
            0 => {
                let e = self.fall_pos - h;
                self.fall_pos += 1;
                if self.fall_pos >= h {
                    self.fall_stage = 1;
                    self.fall_pos = 0;
                }
                (w >> 1, e)
            }
            1 => {
                let d = (w >> 1) - self.fall_pos;
                self.fall_pos += 1;
                if d <= (w >> 4) + 2 {
                    self.fall_stage = 2;
                }
                (d, 1)
            }
            2 => ((w >> 4) + 2, 1),
            _ => (0, 0),
        };
        if self.beat(a) {
            for x in d + 4..d + 12 {
                self.drip(x, e, x, bottom + e, amp, 0xfe, &a.wave[0]);
                self.drip(w - x, e, w - x, bottom + e, amp, 0xfe, &a.wave[1]);
            }
            let n = self.rng.rand() % 10 + 1;
            for _ in 0..n {
                let y = (((self.rng.rand() % s.h) as f64) * fy) as i32;
                self.put(0, y, 0xfe);
                let x = (((self.rng.rand() % s.w) as f64) * fx) as i32;
                self.put(x, h - 1, 0xfe);
                let x = (((self.rng.rand() % s.w) as f64) * fx) as i32;
                self.put(x, h - 1, 0xfe);
                let y = (((self.rng.rand() % s.h) as f64) * fy) as i32;
                self.put(w - 1, y, 0xfe);
            }
            if self.fall_stage == 2 {
                if self.rng.rand() % 16 == 0 {
                    let c = (self.rng.rand() % 127) as u8 + 0x7f;
                    self.fill(c);
                }
                if self.rng.rand() % 4 == 0 {
                    self.line(0, e, 0, bottom, 0xfe);
                    self.line(w - 1, e, w - 1, bottom, 0xfe);
                }
                if self.rng.rand() % 4 == 0 {
                    self.flag = !self.flag;
                }
            }
        }
        self.border();
        if self.loud(a) {
            for x in d..d + 3 {
                self.drip(x, e, x, bottom + e, amp, 0xfe, &a.wave[0]);
                self.drip(w - x, e, w - x, bottom + e, amp, 0xfe, &a.wave[1]);
            }
        }
        self.warp_swap(0);
        self.blur_swap();
    }

    /// Down the Drain (0x4b8bbfa3).
    fn drain(&mut self, a: &Audio) {
        let Geom { w, h, cx, cy, .. } = self.g;
        self.pal_choose(13, 13);
        let (lo, hi, d) = (-0.75f32, 0.75f32, 0.01f32 as f64);
        if self.beat(a) {
            let s = self.drain_scale;
            if (s >= hi || s <= lo) && self.rng.rand() % 5 == 0 {
                self.flag = !self.flag;
            }
            if self.rng.rand() % 10 == 0 {
                self.drain_grid += 20;
            }
        }
        if self.flag {
            if self.drain_scale < hi {
                self.drain_scale = (self.drain_scale as f64 + d) as f32;
            }
        } else if self.drain_scale > lo {
            self.drain_scale = (self.drain_scale as f64 - d) as f32;
        }
        self.blur_swap();
        self.border();
        self.warp_swap(0);
        let ang = self.angle;
        let ang2 = (ang as f64 + 1.5707950592041016) as f32;
        let s = self.sg();
        let k = s.cy as f64 * self.drain_scale as f64;
        let t1 = ftol(fsin(ang as f64).fmul(k));
        let t2 = ftol(fcos(ang as f64).fmul(k));
        self.fan(ang2, s.h, w - t2 - cx, h - t1 - cy, s.cy >> 2, 0xfe, &a.wave[0]);
        self.fan(ang2, s.h, t2 - cx + w, t1 - cy + h, s.cy >> 2, 0xfe, &a.wave[1]);
        self.border();
        if self.drain_grid != 0 {
            let mut x = 25;
            while x < w - 2 {
                let mut y = 25;
                while y < h - 2 {
                    self.put(x - 1, y, 0xfe);
                    self.put(x + 1, y, 0xfe);
                    self.put(x, y, 0xfe);
                    self.put(x, y - 1, 0xfe);
                    self.put(x, y + 1, 0xfe);
                    y += 25;
                }
                x += 25;
            }
            self.drain_grid -= 1;
        }
        self.angle = (self.angle as f64 + d) as f32;
    }

    /// The enhanced mode the window asks for, if enhanced.
    fn wanted_hi(&self) -> Option<Hi> {
        let (ww, wh) = self.window;
        let r = self.reference;
        (self.enhanced && ww > 0 && wh > 0).then(|| Hi::fit(ww as i32, wh as i32, (r.w, r.h)).2)
    }

    /// The surfaces at the reference size, or enhanced at the window's.
    fn make_surfaces(&mut self, hi: Option<Hi>) {
        let r = self.reference;
        let (w, h, (nw, nh)) = match hi {
            Some(hi) => {
                let (w, h, _) = Hi::fit(hi.nw, hi.nh, (r.w, r.h));
                (w, h, (hi.nw, hi.nh))
            }
            None => (r.w, r.h, (r.w, r.h)),
        };
        self.hi = hi;
        self.g = Geom { sw: r.w, sh: r.h, ..Geom::new(w, h) };
        self.rec = (self.record && hi.is_some()).then(Default::default);
        if let Some(rec) = &mut self.rec {
            rec.pass(crate::record::Pass::Reset { w: nw as u32, h: nh as u32 });
            (self.a, self.b) = (Surf::new(0, 0), Surf::new(0, 0));
        } else {
            self.a = Surf::new(nw, nh);
            self.b = Surf::new(nw, nh);
        }
        self.out = Surface::new(nw as usize, nh as usize);
    }

    /// The picture (smooth motion: `view`/256 of a frame on).
    fn present(&mut self, fill: bool, view: u32) {
        let _t = crate::profile::span("present");
        if let Some(hi) = self.hi {
            return self.present_hi(fill, hi, view);
        }
        let (w, h) = (self.g.w as usize, self.g.h as usize);
        let rgb = |e: [u8; 3]| (e[0] as u32) << 16 | (e[1] as u32) << 8 | e[2] as u32;
        let px1 = rgb(self.pal[1]);
        for y in 0..h {
            let src = &self.a.px[(h - 1 - y) * w..][..w];
            for (d, &s) in self.out.row_mut(y).iter_mut().zip(src) {
                *d = if fill { px1 } else { rgb(self.pal[s as usize]) };
            }
        }
    }
}

impl Visualization for Ambience {
    fn title(&self) -> &str {
        "Ambience"
    }

    /// `Render` (0x4b724a07).
    fn render(&mut self, levels: &TimedLevel) {
        let want = self.wanted_hi();
        let recording = self.record && want.is_some();
        if !self.created || want != self.hi || recording != self.rec.is_some() {
            // Creating the surfaces (0x4b63b198) fills both with index 1, then
            // initialises the preset again.
            self.created = true;
            if want != self.hi || want.is_some() {
                self.make_surfaces(want);
            }
            // (Recorded, only the picture: the scratch surface is always written
            // whole before it is read.)
            self.fill(1);
            self.b.fill(1);
            self.init(self.preset);
        }
        let stereo = self.channels == 2;
        let audio = Audio {
            freq: levels.frequency[0],
            wave: [levels.waveform[0], levels.waveform[if stereo { 1 } else { 0 }]],
        };
        // Smooth motion: the frames once a frame of time (`frames` of them now), the
        // picture shown flowing on between them.
        let smooth = self.hi.is_some() && self.pace.smooth();
        let frames = if smooth { self.pace.tick() } else { 1 };
        let view = if smooth { crate::wmp::hires::view_part(self.pace.frac()) } else { 0 };
        match levels.state {
            PlayState::Playing => {
                for _ in 0..frames {
                    self.flow_map = None;
                    if self.fading {
                        self.pal_step();
                    }
                    self.stop_frames = 300;
                    self.run(self.preset, &audio);
                }
                self.present(false, view);
            }
            PlayState::Stopped => {
                for _ in 0..frames {
                    self.flow_map = None;
                    self.stop_frames -= 1;
                    if self.stop_frames > 0 {
                        self.blur_swap();
                        self.frame(1);
                    }
                }
                self.present(self.stop_frames <= 0, view);
            }
            PlayState::Paused => self.present(false, view),
        }
    }

    fn frame(&self) -> &Surface {
        &self.out
    }

    fn preset_names(&self) -> &[&'static str] {
        &PRESETS
    }

    fn resize(&mut self, width: usize, height: usize) {
        self.window = (width, height);
    }

    /// Enhanced Ambience: see `hi`. The surfaces are made again (filled with 1, the
    /// preset initialised) when the mode or, enhanced, the window's size changes.
    fn set_enhanced(&mut self, on: bool) -> bool {
        self.enhanced = on;
        true
    }

    fn enhanced(&self) -> bool {
        self.enhanced
    }

    fn set_step(&mut self, step: f64) -> bool {
        self.pace.set(step);
        true
    }

    /// The surfaces are made again (filled with 1, the preset initialised) at the
    /// next render.
    fn set_recording(&mut self, on: bool) -> bool {
        self.record = on;
        true
    }

    fn take_script(&mut self) -> Option<crate::record::Script> {
        self.rec.as_mut().map(|r| r.take())
    }

    fn current_preset(&self) -> usize {
        self.preset as usize
    }

    fn select_preset(&mut self, index: usize) -> bool {
        i32::try_from(index).is_ok_and(|i| self.set_preset(i))
    }

    fn params(&self) -> Vec<Param> {
        Self::knobs(self.preset, &self.sg()).into_iter().map(|(p, _)| p).collect()
    }

    fn param(&self, index: usize) -> Option<f64> {
        let g = self.sg();
        (index < Self::knobs(self.preset, &g).len()).then(|| self.knob(self.preset, index, &g))
    }

    fn set_param(&mut self, index: usize, value: f64) -> bool {
        let g = self.sg();
        let knobs = Self::knobs(self.preset, &g);
        let Some(v) = knobs.get(index).and_then(|(p, _)| p.clamp(value)) else { return false };
        if self.param(index) == Some(v) {
            return true;
        }
        self.edits.resize(knobs.len(), None);
        self.edits[index] = Some(v);
        // The preset starts again with the new numbers (its tables and maps are made
        // there); the picture stays.
        self.init(self.preset);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Enhanced mode makes the original's `rand()` calls, frame by frame, so Random
    /// picks the same presets at the same moments whatever the window's shape.
    #[test]
    fn enhanced_keeps_the_rand_stream() {
        let mk = || {
            let mut a = Ambience::with_rand_state(99);
            a.set_time(1234);
            a.media_info(2);
            a.set_preset(0);
            a
        };
        let mut orig = mk();
        let mut enh = [(480, 270), (300, 540)].map(|(w, h)| {
            let mut a = mk();
            a.resize(w, h);
            a.set_enhanced(true);
            a
        });
        let mut lv = TimedLevel { state: PlayState::Playing, ..Default::default() };
        let mut r = MsvcRand::with_seed(7);
        for f in 0..3000 {
            for c in 0..2 {
                for i in 0..1024 {
                    lv.frequency[c][i] = (r.rand() % 256) as u8 >> (i / 128);
                    lv.waveform[c][i] = (128 + r.rand() % 120 - 60) as u8;
                }
            }
            orig.render(&lv);
            for a in &mut enh {
                a.render(&lv);
                assert_eq!(orig.rng.state(), a.rng.state(), "{:?}, frame {f}", a.window);
                assert_eq!(orig.rnd_preset, a.rnd_preset);
            }
        }
    }
}
