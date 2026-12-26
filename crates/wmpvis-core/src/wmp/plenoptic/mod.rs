//! Plenoptic (`wmp.dll`), see `docs/re/wmp-plenoptic.md`.
//!
//! A software renderer drawing into a 256×192 DIB (the default
//! `Plenoptic_Resolution`) that the host stretches to the window. Each preset is
//! one effect layer drawing into the canvas, usually through a blur-and-fade
//! feedback loop; "Random" switches layers every two minutes. Time is the
//! `GetTickCount` difference between frames.
//!
//! Arithmetic follows the x87 code at 53-bit precision (`f64`).

mod canvas;
mod hi;
mod particles;

use canvas::{Canvas, Mode, gradient};
use hi::HiCanvas;
use particles::{Kind, Particles, Tune};

use crate::pace::Pace;
use crate::params::{Kind as PKind, Param};
use crate::surface::Surface;
use crate::wmp::hires::{Hi, par_bands};
use crate::x87::{fcos, fsin, ftol};
use crate::{MsvcRand, PlayState, Rand, TimedLevel, Visualization};

pub const PRESETS: [&str; 7] = ["Random", "Smokey Circles", "Smokey Lines", "Vox", "Flame", "Fountain", "Spyro"];

/// The resolution table at 0x4b9cb438, indexed by `Plenoptic_Resolution`.
pub const RESOLUTIONS: [(i32, i32); 6] = [(256, 192), (320, 200), (320, 240), (384, 288), (512, 384), (640, 480)];

/// What the layers read of the frame: the copy of `TimedLevel` at 0x4b9ccd60.
struct Audio {
    /// `frequency[2][1024]` then `waveform[2][1024]`, as one array: Vox reads past
    /// the end of a channel.
    bytes: [u8; 4096],
}

impl Audio {
    fn freq(&self, i: usize) -> u8 {
        self.bytes[i]
    }

    fn wave(&self, ch: usize, i: usize) -> u8 {
        self.bytes[2048 + ch * 1024 + i]
    }
}

/// The layers' numbers and colours (the original's constants; a panel edits
/// them, see `params`). Colours are the canvas's `0xAARRGGBB`.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Looks {
    /// Smokey Circles: seconds per colour cycle (+0x123b8), the two rings' radii
    /// (of the height), the zoom and fade.
    pub circle_period: f64,
    pub circle_radius: [f64; 2],
    pub circle_zoom: f64,
    pub circle_fade: u8,
    /// Smokey Lines: zoom, fade, and channel 0's and 1's colours.
    pub line_zoom: f64,
    pub line_fade: u8,
    pub line_colors: [u32; 2],
    /// Vox: fade, and the bars' colours at the middle and the ends.
    pub vox_fade: u8,
    pub vox_colors: [u32; 2],
}

impl Default for Looks {
    fn default() -> Self {
        Self {
            circle_period: 120.0,
            circle_radius: [0.25, 0.255],
            circle_zoom: 1.05,
            circle_fade: 4,
            line_zoom: 1.03,
            line_fade: 4,
            line_colors: [0xffa00000, 0xff0000a0],
            vox_fade: 4,
            vox_colors: [0xffffa000, 0xffffff00],
        }
    }
}

/// A layer's bookkeeping (0x4b8cdcaf): initialised on first use, then its clock
/// advances by the frame time after each render.
#[derive(Default)]
struct Layer {
    ready: bool,
    time: f64,
}

/// Marks `l` initialised; true if it was not, so the caller runs the layer's
/// init.
fn begin(l: &mut Layer) -> bool {
    let fresh = !l.ready;
    if fresh {
        l.ready = true;
        l.time = 0.0;
    }
    fresh
}

/// 0x4b8d013a: a closed curve of 1024 segments around `(cx, cy)`, radius
/// `waveform × r / 256`.
fn circle(c: &mut Canvas, a: &Audio, cx: f64, cy: f64, r: f64, ch: usize, color: u32) {
    let (mut px, mut py) = (0.0, 0.0);
    for i in 0..=1024 {
        let ang = i as f64 * std::f64::consts::TAU * 0.0009765625;
        let rad = a.wave(ch, i & 0x3ff) as f64 * r * 0.00390625;
        let x = fcos(ang).fmul(rad) + cx;
        let y = fsin(ang).fmul(rad) + cy;
        if i != 0 {
            c.line(px, py, x, y, color);
        }
        (px, py) = (x, y);
    }
}

/// 0x4b8d0219: the waveform as 1024 segments across `w`, `h` high.
#[allow(clippy::too_many_arguments)]
fn wave_line(c: &mut Canvas, a: &Audio, cx: f64, cy: f64, w: f64, h: f64, ch: usize, color: u32) {
    let left = cx - w * 0.5;
    let half = cy * 0.5;
    let (mut px, mut py) = (0.0, 0.0);
    for i in 0..=1024 {
        let x = i as f64 * 0.0009765625 * w + left;
        let y = a.wave(ch, i & 0x3ff) as f64 * h * 0.00390625 + cy - half;
        if i != 0 {
            c.line(px, py, x, y, color);
        }
        (px, py) = (x, y);
    }
}

/// 0x4b8d02fd: mirrored spectrum bars from the centre outwards, channel 0 to
/// the left and channel 1 to the right, each a gradient line up and one down.
#[allow(clippy::too_many_arguments)]
fn spectrum(c: &mut Canvas, a: &Audio, cx: f64, cy: f64, w: f64, h: f64, c0: u32, c1: u32) {
    let amp = c.h as f64 * h * 0.001953125;
    let scale = 2048.0 / (c.w as f64 * w);
    let half = w * 0.5;
    let fw = (c.w - 1) as f64;
    let left = ftol((cx - half) * fw);
    let right = ftol((half + cx) * fw);
    let mid = ftol(fw * cx);
    let ym = ftol((c.h - 1) as f64 * cy);
    let ymf = ym as f64;
    let bar = |c: &mut Canvas, x: i32, i: i32, base: usize| {
        let v = a.freq(base + ftol(i as f64 * scale) as usize) as f64 * amp;
        let (ya, yb) = (ftol(ymf + v), ftol(ymf - v));
        if ya != yb {
            c.vline_gradient(x, ym, ya, c0, c1);
            c.vline_gradient(x, ym, yb, c0, c1);
        }
    };
    let (mut x, mut i) = (mid, 0);
    while x > left {
        bar(c, x, i, 1);
        x -= 1;
        i += 1;
    }
    let (mut x, mut i) = (mid, 0);
    while x < right {
        bar(c, x, i, 0x401);
        x += 1;
        i += 1;
    }
}

/// Smokey Circles (vtable 0x4b8cde1c).
struct Circles {
    layer: Layer,
    canvas: Canvas,
    /// +0x103b8 and +0x113b8: two 512-colour ramps each, there and back.
    pal: [Vec<u32>; 2],
}

impl Circles {
    fn new() -> Self {
        Self { layer: Layer::default(), canvas: Canvas::default(), pal: [Vec::new(), Vec::new()] }
    }

    /// 0x4b8d1394.
    fn init(&mut self) {
        for p in &mut self.pal {
            p.clear();
        }
        gradient(0xff0000ff, 0xffffff00, 0x200, &mut self.pal[0]);
        gradient(0xffffff00, 0xff0000ff, 0x200, &mut self.pal[0]);
        gradient(0xff00ff00, 0xffffa000, 0x200, &mut self.pal[1]);
        gradient(0xffffa000, 0xff00ff00, 0x200, &mut self.pal[1]);
    }

    /// The two rings' colours now.
    fn colours(&self, period: f64) -> (u32, u32) {
        let inv = 1.0 / period;
        let time = self.layer.time;
        let c0 = self.pal[0][(ftol(inv * time * 1024.0) & 0x3ff) as usize];
        let c1 = self.pal[1][(ftol(inv * time * 1126.4) & 0x3ff) as usize];
        (c0, c1)
    }

    /// 0x4b8d1415.
    fn render(&mut self, t: &mut Canvas, a: &Audio, k: &Looks) {
        let (c0, c1) = self.colours(k.circle_period);
        let c = &mut self.canvas;
        c.match_size(t);
        c.mode = Mode::Average;
        t.fade = k.circle_fade;
        t.blur_into(c);
        let [r0, r1] = k.circle_radius;
        circle(c, a, 0.35, 0.5, r0, 0, c0);
        circle(c, a, 0.35, 0.5, r1, 0, c0);
        circle(c, a, 0.65, 0.5, r0, 1, c1);
        circle(c, a, 0.65, 0.5, r1, 1, c1);
        c.zoom_into(t, k.circle_zoom);
    }
}

/// Smokey Lines (vtable 0x4b8ce15c).
#[derive(Default)]
struct Lines {
    layer: Layer,
    canvas: Canvas,
}

impl Lines {
    /// 0x4b8d1587.
    fn render(&mut self, t: &mut Canvas, a: &Audio, k: &Looks) {
        let c = &mut self.canvas;
        c.match_size(t);
        c.mode = Mode::Add;
        t.fade = k.line_fade;
        t.blur_into(c);
        let [c0, c1] = k.line_colors;
        wave_line(c, a, 0.5, 0.25, 1.0, 0.5, 0, c0);
        wave_line(c, a, 0.5, 0.26, 1.0, 0.5, 0, c0);
        wave_line(c, a, 0.5, 0.75, 1.0, 0.5, 1, c1);
        wave_line(c, a, 0.5, 0.74, 1.0, 0.5, 1, c1);
        c.zoom_into(t, k.line_zoom);
    }
}

/// Vox (vtable 0x4b8cea58): draws straight into the main canvas.
fn vox(t: &mut Canvas, a: &Audio, k: &Looks) {
    t.mode = Mode::Set;
    spectrum(t, a, 0.5, 0.5, 1.0, 1.0, k.vox_colors[0], k.vox_colors[1]);
    t.fade = k.vox_fade;
    t.blur_in_place();
}

pub struct Plenoptic {
    /// +0x6e8: `SetCurrentPreset`, 0 is Random.
    preset: i32,
    /// +0x6a8: `MediaInfo` channel count; 1 copies channel 0 over channel 1.
    channels: i32,
    rng: MsvcRand,
    /// +0x6f0: seconds until Random picks again.
    timer: f64,
    /// +0x6ec: the layer drawing, 0..6.
    effect: i32,
    /// +0x6e0: the previous frame's tick.
    last_tick: Option<u32>,
    /// Ticks set by the host; otherwise derived from the time stamp.
    clock: Option<u32>,
    /// 0x4b9cdd80: the RMS of both waveforms.
    level: f64,
    audio: Audio,
    /// +0x708: the canvas over the DIB.
    target: Canvas,
    /// +0x6f8: frames of fading left after playback stops.
    fade_frames: i32,
    circles: Circles,
    lines: Lines,
    vox: Layer,
    /// Flame, Fountain, Spyro.
    particles: [(Layer, Particles); 3],
    out: Surface,
    black: bool,
    enhanced: bool,
    window: (usize, usize),
    /// Enhanced mode's canvas (see `hi`).
    hc: Option<Box<HiCanvas>>,
    /// Enhanced mode records its passes for the GPU (`record`).
    record: bool,
    /// Smooth motion ([`Visualization::set_step`]), and whether this render
    /// completes a frame.
    pace: Pace,
    whole: u32,
    looks: Looks,
    /// The settings before a panel's first edit, put back by `set_preset`: the
    /// looks, and each particle layer's (emitted, capacity, fade, spin, turn).
    unedited: Option<(Looks, [Tune; 3])>,
}

impl Default for Plenoptic {
    fn default() -> Self {
        Self::new()
    }
}

impl Plenoptic {
    pub fn new() -> Self {
        let (w, h) = RESOLUTIONS[0];
        Self {
            preset: 0,
            channels: 2,
            rng: MsvcRand::new(),
            timer: 0.0,
            effect: 0,
            last_tick: None,
            clock: None,
            level: 0.0,
            audio: Audio { bytes: [0; 4096] },
            target: Canvas::new(w, h),
            fade_frames: 0x40,
            circles: Circles::new(),
            lines: Lines::default(),
            vox: Layer::default(),
            particles: [Kind::Flame, Kind::Fountain, Kind::Spyro].map(|k| (Layer::default(), Particles::new(k))),
            out: Surface::new(w as usize, h as usize),
            black: false,
            enhanced: false,
            window: (0, 0),
            hc: None,
            record: false,
            pace: Pace::default(),
            whole: 1,
            looks: Looks::default(),
            unedited: None,
        }
    }

    /// Whether renders are smooth: enhanced, at less than a frame each.
    fn smooth(&self) -> bool {
        self.enhanced && self.pace.smooth()
    }

    /// Starts `rand()` at `state` instead of a fresh thread's 1 (what the harness
    /// has).
    pub fn with_rand_state(state: u32) -> Self {
        Self { rng: MsvcRand::with_seed(state), ..Self::new() }
    }

    pub fn media_info(&mut self, channels: i32) {
        self.channels = channels;
    }

    /// The `GetTickCount` value for the next frame, in milliseconds.
    pub fn set_clock(&mut self, ms: u32) {
        self.clock = Some(ms);
    }

    /// 0x4b8cd8eb: 0..=7 are accepted (7 draws nothing but the frame).
    pub fn set_preset(&mut self, preset: i32) -> bool {
        if !(0..=7).contains(&preset) {
            return false;
        }
        self.preset = preset;
        if let Some((looks, tunes)) = self.unedited.take() {
            self.looks = looks;
            for ((_, p), t) in self.particles.iter_mut().zip(tunes) {
                p.set_tune(t);
            }
        }
        true
    }

    /// 0x4b8cda18: copies the levels and measures the frame time in seconds.
    fn take_levels(&mut self, levels: &TimedLevel) -> f64 {
        // Smooth motion takes the levels once a frame: shapes are drawn from the
        // frame's audio, as the original's, however often.
        if self.whole > 0 {
            let b = &mut self.audio.bytes;
            for ch in 0..2 {
                let src = if self.channels == 1 { 0 } else { ch };
                b[ch * 1024..][..1024].copy_from_slice(&levels.frequency[src]);
                b[2048 + ch * 1024..][..1024].copy_from_slice(&levels.waveform[src]);
            }
        }
        let now = self.clock.take().unwrap_or((levels.time_stamp / 10_000) as u32);
        let last = self.last_tick.replace(now).unwrap_or(now);
        let d = now.wrapping_sub(last) as i32;
        let mut dt = d as f64;
        if d < 0 {
            dt += 4294967296.0;
        }
        dt *= 0.001;
        // Smooth motion: each render is its step of a 30th of a second (renders that
        // share levels share a time stamp).
        if self.smooth() {
            dt = self.pace.step() / 30.0;
        }
        if levels.state != PlayState::Playing {
            dt = 0.0;
        }
        self.measure();
        dt
    }

    /// 0x4b8d0d7f. The peak/valley beat test there only feeds a layer whose
    /// sprite is never drawn, so only the level is kept.
    fn measure(&mut self) {
        let mut sum = 0i32;
        for i in 0..1024 {
            let r = self.audio.wave(1, i) as i32 - 0x80;
            let l = self.audio.wave(0, i) as i32 - 0x80;
            sum = r * r + (l * l + sum);
        }
        self.level = (sum as f64 * 0.00048828125).sqrt();
    }

    /// 0x4b8ce169: picks the layer and runs it.
    fn step(&mut self, dt: f64) {
        if self.preset == 0 {
            if self.timer <= 0.0 || self.timer.is_nan() {
                self.timer = 120.0;
                self.effect = self.rng.rand() % 6;
            }
            self.timer -= dt;
        } else {
            self.effect = self.preset - 1;
        }
        let (smooth, frac, whole) = (self.smooth(), self.pace.frac(), self.whole);
        let (t, a, level, k) = (&mut self.target, &self.audio, self.level, self.looks);
        let w = t.w;
        let hc = self.hc.as_deref_mut();
        match self.effect {
            0 => {
                if begin(&mut self.circles.layer) {
                    self.circles.init();
                }
                match hc {
                    Some(h) => {
                        let (c0, c1) = self.circles.colours(k.circle_period);
                        t.fade = k.circle_fade;
                        h.blur(t.fade, false);
                        h.circles(a, c0, c1, k.circle_radius);
                        h.zoom(k.circle_zoom);
                    }
                    None => self.circles.render(t, a, &k),
                }
                self.circles.layer.time += dt;
            }
            1 => {
                begin(&mut self.lines.layer);
                match hc {
                    Some(h) => {
                        t.fade = k.line_fade;
                        h.blur(t.fade, false);
                        h.lines(a, k.line_colors);
                        h.zoom(k.line_zoom);
                    }
                    None => self.lines.render(t, a, &k),
                }
                self.lines.layer.time += dt;
            }
            2 => {
                begin(&mut self.vox);
                match hc {
                    Some(h) => {
                        // (Smooth motion: the bars are set once a frame, and fade
                        // between.)
                        if whole > 0 {
                            h.spectrum(a, k.vox_colors);
                        }
                        t.fade = k.vox_fade;
                        h.blur(t.fade, true);
                    }
                    None => vox(t, a, &k),
                }
                self.vox.time += dt;
            }
            e @ 3..=5 => {
                let (layer, p) = &mut self.particles[e as usize - 3];
                if begin(layer) {
                    p.init(w);
                }
                match hc {
                    // Smooth motion: the original's frames, the sprites drawn between
                    // the last two (`Particles::set_frac`).
                    Some(h) if smooth => {
                        for _ in 0..whole {
                            p.simulate(level, 1.0 / 30.0, &mut self.rng);
                        }
                        p.set_frac(frac);
                        h.particles(p);
                        t.fade = p.fade();
                        h.blur(t.fade, true);
                    }
                    Some(h) => {
                        p.set_frac(1.0);
                        p.simulate(level, dt, &mut self.rng);
                        h.particles(p);
                        t.fade = p.fade();
                        h.blur(t.fade, true);
                    }
                    None => p.render(t, level, dt, &mut self.rng),
                }
                layer.time += dt;
            }
            _ => {}
        }
        match self.hc.as_deref_mut() {
            Some(h) => h.frame(),
            None => self.frame_border(),
        }
    }

    fn wanted_hi(&self) -> Option<Hi> {
        let (ww, wh) = self.window;
        (self.enhanced && ww > 0 && wh > 0).then(|| Hi::fit(ww as i32, wh as i32, RESOLUTIONS[0]).2)
    }

    /// Enhanced: a native canvas for the window (cleared); else the original's.
    fn make_canvas(&mut self, hi: Option<Hi>) {
        match hi {
            Some(hi) => {
                let (lw, lh, _) = Hi::fit(hi.nw, hi.nh, RESOLUTIONS[0]);
                self.hc = Some(Box::new(HiCanvas::new(hi, lw, lh, self.record, self.pace.step())));
                self.out = Surface::new(hi.nw as usize, hi.nh as usize);
            }
            None => {
                self.hc = None;
                self.target.fill(0);
                self.out = Surface::new(self.target.w as usize, self.target.h as usize);
            }
        }
    }

    /// The layer at +0xd60f8 (0x4b8d1255), run after every effect: a black frame
    /// around the canvas, in the canvas's current mode.
    fn frame_border(&mut self) {
        let t = &mut self.target;
        t.line(0.0, 0.0, 1.0, 0.0, 0xff000000);
        t.line(1.0, 0.0, 1.0, 1.0, 0xff000000);
        t.line(1.0, 1.0, 0.0, 1.0, 0xff000000);
        t.line(0.0, 1.0, 0.0, 0.0, 0xff000000);
    }

    fn present(&mut self) {
        if let Some(rec) = self.hc.as_mut().and_then(|h| h.rec.as_mut()) {
            return rec.present(crate::record::Present::Colour { pic: 0, flip: true, black: self.black });
        }
        if let Some(hc) = &self.hc {
            let (w, h) = (hc.hi.nw as usize, hc.hi.nh as usize);
            let black = self.black;
            par_bands(self.out.pixels_mut(), w, |y0, band| {
                for (r, row) in band.chunks_mut(w).enumerate() {
                    let src = &hc.t[(h - 1 - y0 - r) * w..][..w];
                    for (d, s) in row.iter_mut().zip(src) {
                        let b = |v: u16| ((v as u32 + 128) >> 8).min(255);
                        *d = if black { 0 } else { b(s[2]) << 16 | b(s[1]) << 8 | b(s[0]) };
                    }
                }
            });
            return;
        }
        let (w, h) = (self.target.w as usize, self.target.h as usize);
        for y in 0..h {
            let src = &self.target.px[(h - 1 - y) * w..][..w];
            for (d, s) in self.out.row_mut(y).iter_mut().zip(src) {
                *d = if self.black { 0 } else { s & 0xffffff };
            }
        }
    }
}

/// What a parameter of `Plenoptic::knobs` sets.
#[derive(Clone, Copy)]
enum Knob {
    Period,
    Radius(usize),
    Zoom,
    Fade,
    Color(usize),
    Emit,
    Cap,
    Spin,
    Turn,
}

/// The canvas's `0xAARRGGBB` as a panel's `0x00BBGGRR`, and back (opaque).
fn to_ref(c: u32) -> u32 {
    (c >> 16 & 0xff) | (c & 0xff00) | (c & 0xff) << 16
}

fn from_ref(c: u32) -> u32 {
    0xff000000 | to_ref(c)
}

impl Plenoptic {
    /// The selected preset's parameters (Random and the empty 7th have none).
    fn knobs(&self) -> Vec<(Param, Knob)> {
        use PKind::*;
        let g = match self.preset {
            1 => "Smokey Circles",
            2 => "Smokey Lines",
            3 => "Vox",
            4 => "Flame",
            5 => "Fountain",
            6 => "Spyro",
            _ => return Vec::new(),
        };
        let p = |id: &str, label: &str, kind: PKind, k: Knob| (Param::new(id, label, g, kind), k);
        let fade = p("fade", "Fade", Int { min: 0, max: 255 }, Knob::Fade);
        let zoom = p("zoom", "Zoom", Float { min: 1.0, max: 1.2 }, Knob::Zoom);
        match self.preset {
            1 => vec![
                p("period", "Colour cycle (s)", Float { min: 1.0, max: 600.0 }, Knob::Period),
                p("radius", "Ring radius", Float { min: 0.0, max: 0.5 }, Knob::Radius(0)),
                p("radius2", "Second ring", Float { min: 0.0, max: 0.5 }, Knob::Radius(1)),
                zoom,
                fade,
            ],
            2 => vec![
                zoom,
                fade,
                p("color", "Channel 1", Color, Knob::Color(0)),
                p("color2", "Channel 2", Color, Knob::Color(1)),
            ],
            3 => vec![fade, p("color", "Middle", Color, Knob::Color(0)), p("color2", "Ends", Color, Knob::Color(1))],
            n => {
                let mut v = vec![
                    p("emit", "Emitted a frame", Int { min: 0, max: 200 }, Knob::Emit),
                    p("cap", "Most particles", Int { min: 0, max: 10000 }, Knob::Cap),
                    fade,
                ];
                if n == 6 {
                    v.push(p("spin", "Emitter turns a second", Float { min: -2.0, max: 2.0 }, Knob::Spin));
                    v.push(p("turn", "Camera turns a second", Float { min: -1.0, max: 1.0 }, Knob::Turn));
                }
                v
            }
        }
    }

    fn tune(&self) -> Tune {
        self.particles[(self.preset as usize).clamp(4, 6) - 4].1.tune()
    }
}

impl Visualization for Plenoptic {
    fn title(&self) -> &str {
        "Plenoptic"
    }

    /// `Render` (0x4b8ce422).
    fn render(&mut self, levels: &TimedLevel) {
        let want = self.wanted_hi();
        let have = self.hc.as_ref().map(|h| (h.hi, h.rec.is_some()));
        if want.map(|hi| (hi, self.record)) != have {
            self.make_canvas(want);
        }
        self.whole = if self.smooth() { self.pace.tick() } else { 1 };
        let dt = self.take_levels(levels);
        self.black = false;
        match levels.state {
            PlayState::Playing => {
                self.fade_frames = 0x40;
                self.step(dt);
            }
            _ if self.fade_frames < 1 => self.black = true,
            _ => {
                // (Smooth motion: frames of fading, each render its step of one.)
                if self.whole > 0 {
                    self.fade_frames -= 1;
                }
                match self.hc.as_deref_mut() {
                    Some(h) => h.blur(self.target.fade, true),
                    None => self.target.blur_in_place(),
                }
            }
        }
        self.present();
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

    /// Enhanced Plenoptic: see `hi`. The canvas is made again (cleared) when the mode
    /// or, enhanced, the window's size changes; the layers carry on.
    fn set_enhanced(&mut self, on: bool) -> bool {
        self.enhanced = on;
        true
    }

    fn enhanced(&self) -> bool {
        self.enhanced
    }

    fn set_step(&mut self, step: f64) -> bool {
        self.pace.set(step);
        let s = self.pace.step();
        if let Some(h) = &mut self.hc {
            h.set_step(s);
        }
        true
    }

    fn set_recording(&mut self, on: bool) -> bool {
        self.record = on;
        true
    }

    fn take_script(&mut self) -> Option<crate::record::Script> {
        self.hc.as_mut().and_then(|h| h.rec.as_mut()).map(|r| r.take())
    }

    fn current_preset(&self) -> usize {
        self.preset as usize
    }

    fn params(&self) -> Vec<Param> {
        self.knobs().into_iter().map(|(p, _)| p).collect()
    }

    fn param(&self, index: usize) -> Option<f64> {
        let (_, k) = *self.knobs().get(index)?;
        let l = &self.looks;
        let (lines, t) = (self.preset == 2, self.tune());
        Some(match k {
            Knob::Period => l.circle_period,
            Knob::Radius(i) => l.circle_radius[i],
            Knob::Zoom if lines => l.line_zoom,
            Knob::Zoom => l.circle_zoom,
            Knob::Fade => f64::from(match self.preset {
                1 => l.circle_fade,
                2 => l.line_fade,
                3 => l.vox_fade,
                _ => t.fade,
            }),
            Knob::Color(i) if lines => to_ref(l.line_colors[i]) as f64,
            Knob::Color(i) => to_ref(l.vox_colors[i]) as f64,
            Knob::Emit => t.emit as f64,
            Knob::Cap => t.cap as f64,
            Knob::Spin => t.spin,
            Knob::Turn => t.turn,
        })
    }

    fn set_param(&mut self, index: usize, value: f64) -> bool {
        let knobs = self.knobs();
        let Some((p, k)) = knobs.get(index) else { return false };
        let Some(v) = p.clamp(value) else { return false };
        self.unedited.get_or_insert_with(|| (self.looks, self.particles.each_ref().map(|(_, p)| p.tune())));
        let lines = self.preset == 2;
        let mut t = self.tune();
        let l = &mut self.looks;
        match *k {
            Knob::Period => l.circle_period = v,
            // Rings far beyond the picture only take time to draw.
            Knob::Radius(i) => l.circle_radius[i] = v.clamp(-4.0, 4.0),
            // Below 1 the original's zoom reads outside its canvas.
            Knob::Zoom if lines => l.line_zoom = v.clamp(1.0, 8.0),
            Knob::Zoom => l.circle_zoom = v.clamp(1.0, 8.0),
            Knob::Fade => match self.preset {
                1 => l.circle_fade = v as u8,
                2 => l.line_fade = v as u8,
                3 => l.vox_fade = v as u8,
                _ => t.fade = v as u8,
            },
            Knob::Color(i) if lines => l.line_colors[i] = from_ref(v as u32),
            Knob::Color(i) => l.vox_colors[i] = from_ref(v as u32),
            Knob::Emit => t.emit = v as u32,
            Knob::Cap => t.cap = v as usize,
            Knob::Spin => t.spin = v,
            Knob::Turn => t.turn = v,
        }
        if (4..=6).contains(&self.preset) {
            self.particles[self.preset as usize - 4].1.set_tune(t);
        }
        true
    }

    fn select_preset(&mut self, index: usize) -> bool {
        i32::try_from(index).is_ok_and(|i| self.set_preset(i))
    }
}
