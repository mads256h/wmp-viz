//! Bars and Waves (`wmp.dll`), see `docs/re/wmp-bars.md`.
//!
//! Field comments give the original's offsets from the object (the property
//! interface at +0; `IWMPEffects` is at +0x10).

use super::dib::{Dib, pixel_of};
use crate::pace::Pace;
use crate::params::{self, Param};
use crate::raster;
use crate::rng::{MsvcRand, Rand};
use crate::sa::DbTables;
use crate::surface::Surface;
use crate::x87::ftol;
use crate::{PlayState, TimedLevel, Visualization};

/// Bars of one channel and their peaks: 1024 each (bar `i` is element `2i`, its
/// peak `2i + 1` in the trail history).
const MAX_BARS: usize = 1024;
/// Trail history length (+0xb5e0 + 1); it is a ring indexed by +0xb5d8.
const TRAIL: usize = 16;
/// Enhanced mode: the window size at which the original's pixel sizes are kept.
/// Larger windows scale everything by `min(w / 384, h / 288)`.
const REFERENCE: (f64, f64) = (384.0, 288.0);

/// The settings the property interface exposes (and the presets set).
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// +0x564: added to a falling bar's speed every frame.
    pub bar_accel: f32,
    /// +0x568: added to a falling peak's speed every frame.
    pub peak_accel: f32,
    /// +0x56c: a bar's fall speed (pixels per frame) when it starts falling.
    pub bar_speed: f32,
    /// +0x570: a peak's fall speed when it starts falling.
    pub peak_speed: f32,
    /// +0x574: bar height scale.
    pub gain: f32,
    /// +0x578: bar width in pixels, 0 = fit the window.
    pub bar_width: i32,
    /// +0x584: frames a peak holds before falling.
    pub peak_hold: i32,
    /// +0x588: draw peaks.
    pub peaks: bool,
    /// +0x58c: per-channel colour step of the trail ramps.
    pub fade_step: i32,
    /// +0x590: 0..2 bars (20, 50, 1024 of them), 3 scope, 4 dots.
    pub mode: i32,
    /// +0x594: 0 none, 1..3 trails moving down a pixel a frame, 4 trails in place.
    pub fade: i32,
    /// +0x598, +0x5a0, +0x5a8: background, bar and peak `COLORREF`s.
    pub background: u32,
    pub bar_color: u32,
    pub peak_color: u32,
    /// +0x5b0: gap between bars.
    pub gap: i32,
}

impl Default for Settings {
    /// The constructor's values (0x4b8cb0f2); WMP selects a preset after creating
    /// the effect.
    fn default() -> Self {
        Self {
            bar_accel: 0.0,
            peak_accel: 0.2,
            bar_speed: 5.0,
            peak_speed: 1.0,
            gain: 1.0,
            bar_width: 0,
            peak_hold: 0,
            peaks: true,
            fade_step: 20,
            mode: 1,
            fade: 0,
            background: 0,
            bar_color: 0xffff00,
            peak_color: 0xff,
            gap: 1,
        }
    }
}

pub const PRESETS: [&str; 4] = ["Bars", "Ocean Mist", "Fire Storm", "Scope"];

#[derive(Clone, Copy, Debug, Default)]
struct Falling {
    value: i32,
    speed: f32,
    /// Peaks only: frames held so far.
    held: i32,
    /// Smooth motion: the height in pixels and (peaks) the frames held, unrounded.
    pos: f64,
    held_t: f64,
}

pub struct Bars {
    pub settings: Settings,
    /// The settings before a panel's first edit ([`Visualization::set_param`]),
    /// put back when a preset is selected: edits do not carry over.
    unedited: Option<Settings>,
    preset: i32,
    /// +0x57c, from `MediaInfo`: more than one reads both spectra.
    channels: i32,
    /// +0x5b8 (bars), +0x45b8 (peaks).
    bars: Vec<Falling>,
    peaks: Vec<Falling>,
    /// +0xa5c0: the last rendered frame's time stamp.
    last_time: i64,
    /// +0xa5d0, +0xa5d4: the band edges (Hz) and the bar count they were made for.
    edges_for: i32,
    edges: Vec<f32>,
    /// +0xb5d8 ring position, +0xb5dc elements in use, +0xb5e4 trails active,
    /// +0xb66c heights per element and ring slot.
    ring: usize,
    trail_elems: usize,
    trails: bool,
    history: Vec<i32>,
    dib: Option<Dib>,
    out: Surface,
    rng: MsvcRand,
    db: DbTables,
    power: [f32; 256],
    /// Enhanced mode (see [`Visualization::set_enhanced`]).
    enhanced: bool,
    /// Smooth motion ([`Visualization::set_step`]): the pace, whole frames this
    /// render completes, the trails' shift not yet applied (pixels) and each bar's
    /// jitter (held for a frame).
    pace: Pace,
    whole: u32,
    shift_acc: f64,
    jitter: Vec<i32>,
}

impl Bars {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            settings: Settings::default(),
            unedited: None,
            preset: 0,
            channels: 0,
            bars: vec![Falling::default(); 2 * MAX_BARS],
            peaks: vec![Falling::default(); 2 * MAX_BARS],
            last_time: 0,
            edges_for: 0,
            edges: vec![0.0; MAX_BARS + 1],
            ring: 0,
            trail_elems: 0,
            trails: false,
            history: vec![-1; 2 * MAX_BARS * TRAIL],
            dib: None,
            out: Surface::new(width, height),
            rng: MsvcRand::new(),
            db: DbTables::new(),
            power: power_table(),
            enhanced: false,
            pace: Pace::default(),
            whole: 1,
            shift_acc: 0.0,
            jitter: vec![0; 2 * MAX_BARS],
        }
    }

    /// Whether renders are smooth: enhanced, at less than a frame each.
    fn smooth(&self) -> bool {
        self.enhanced && self.pace.smooth()
    }

    /// Enhanced mode: pixels per original pixel at the current size; 1 otherwise.
    fn scale(&self) -> f64 {
        if !self.enhanced {
            return 1.0;
        }
        let (w, h) = (self.out.width() as f64, self.out.height() as f64);
        (w / REFERENCE.0).min(h / REFERENCE.1)
    }

    /// `n` original pixels at the current scale, at least 1 (enhanced) or exactly
    /// `n` (original).
    fn px(&self, n: i32) -> i32 {
        if !self.enhanced {
            return n;
        }
        ((n as f64 * self.scale()).round() as i32).max(1)
    }

    /// The `rand()` state, which the original shares with the rest of the process.
    pub fn rng_mut(&mut self) -> &mut MsvcRand {
        &mut self.rng
    }

    /// `MediaInfo`: the channel count.
    pub fn media_info(&mut self, channels: i32) {
        self.channels = channels;
    }

    /// Resizes the output; the surface follows on the next render.
    pub fn set_size(&mut self, width: usize, height: usize) {
        if (self.out.width(), self.out.height()) != (width, height) {
            self.out = Surface::new(width, height);
        }
    }

    pub fn preset(&self) -> i32 {
        self.preset
    }

    /// `SetCurrentPreset` (0x4b8ca483). Presets only change what they mention, so
    /// the result depends on what was set before (see `enhancements.md`).
    pub fn set_preset(&mut self, preset: i32) -> bool {
        if !(0..=3).contains(&preset) {
            return false;
        }
        self.preset = preset;
        if let Some(s) = self.unedited.take() {
            self.settings = s;
        }
        let s = &mut self.settings;
        s.background = 0;
        match preset {
            0 => {
                (s.bar_color, s.peak_color) = (0x20b000, 0xff2020);
                (s.fade, s.bar_width, s.bar_speed, s.peak_hold, s.mode, s.gap) = (0, 5, 4.0, 4, 1, 1);
            }
            1 | 2 => {
                (s.bar_color, s.peak_color) = if preset == 1 { (0xff0000, 0xffffff) } else { (0xa5ff, 0xff) };
                (s.bar_width, s.bar_speed) = (0, 4.0);
                (s.fade, s.fade_step) = if preset == 1 { (4, 20) } else { (1, 15) };
                (s.mode, s.gap) = (2, 0);
            }
            _ => {
                s.bar_color = 0xa0ffa0;
                (s.fade, s.mode, s.gap) = (0, 3, 0);
            }
        }
        self.bars.fill(Falling::default());
        self.peaks.fill(Falling::default());
        self.reset_trails();
        true
    }

    /// 0x4b8c97ac.
    fn reset_trails(&mut self) {
        self.history.fill(-1);
        self.trail_elems = 0;
        self.trails = false;
    }

    /// 0x4b8c96b3: 16 colours from the bar (peak) colour towards the background.
    fn ramps(&self) -> ([u32; TRAIL], [u32; TRAIL]) {
        let s = &self.settings;
        let (mut b, mut p) = (s.bar_color, s.peak_color);
        let (mut rb, mut rp) = ([0; TRAIL], [0; TRAIL]);
        for k in 0..TRAIL {
            rb[k] = pixel_of(b);
            rp[k] = pixel_of(p);
            b = fade_toward(b, s.background, s.fade_step);
            p = fade_toward(p, s.background, s.fade_step);
        }
        (rb, rp)
    }

    /// 0x4b8c9c55: `count + 1` band edges from 20 Hz to 22050 Hz, evenly spaced in
    /// log frequency.
    fn make_edges(&mut self, count: i32) {
        let r = (1102.5f64.ln() / count as f64).exp();
        let mut v = 20.0f64;
        for e in &mut self.edges[..=count as usize] {
            *e = v as f32;
            v *= r;
        }
    }

    /// 0x4b8c9b3b: integrates the linear power of a spectrum over each band, treating
    /// bin `k` as covering `[20 + k·b, 20 + (k + 1)·b)` Hz with `b = 22030/1024`, and
    /// converts back to the byte dB scale.
    fn bands(&self, spectrum: &[u8; 1024], out: &mut [u8], count: usize) {
        let bin_width = 22030.0f32 as f64 / 1024.0;
        let mut bin = 0;
        let mut cur = self.power[spectrum[0] as usize];
        let mut rem = 1.0f64;
        for (b, o) in out[..count].iter_mut().enumerate() {
            if bin >= 1024 {
                // The original returns, leaving the rest of its (stack) buffer as it
                // was. The edges add up to 1024 bins, so the last band is reached.
                debug_assert!(false, "band {b} past the spectrum");
                return;
            }
            let mut w = (self.edges[b + 1] as f64 - self.edges[b] as f64) / bin_width;
            let mut acc = 0.0f32;
            while w > 0.0 {
                let m = if w <= rem { w } else { rem };
                acc = (cur as f64 * m + acc as f64) as f32;
                w -= m;
                let w_stored = w as f32;
                rem -= m;
                if rem > 0.0 {
                    continue;
                }
                bin += 1;
                if bin >= 1024 {
                    break;
                }
                cur = self.power[spectrum[bin] as usize];
                rem = 1.0;
                w = w_stored as f64;
            }
            *o = self.db.convert(acc);
        }
    }

    /// 0x4b8c9217: a bar rises instantly and falls with growing speed. Returns the
    /// height before this frame's fall.
    fn bar_value(&mut self, v: i32, i: usize) -> i32 {
        let (speed, accel) = self.speeds(self.settings.bar_speed, self.settings.bar_accel);
        if self.smooth() {
            // The same fall, a step at a time: speed·s, then the speed grows by accel·s.
            let s = self.pace.step();
            let b = &mut self.bars[i];
            if b.pos < v as f64 {
                b.pos = v as f64;
                b.speed = speed;
                return v;
            }
            let old = b.pos;
            b.pos -= b.speed as f64 * s;
            b.speed = (b.speed as f64 + accel as f64 * s) as f32;
            return old.max(0.0) as i32;
        }
        let b = &mut self.bars[i];
        if b.value < v {
            b.value = v;
            b.speed = speed;
            v
        } else {
            let old = b.value;
            b.value = old - ftol(b.speed as f64);
            b.speed = (accel as f64 + b.speed as f64) as f32;
            old.max(0)
        }
    }

    /// A fall speed and acceleration (pixels per frame), scaled in enhanced mode.
    fn speeds(&self, speed: f32, accel: f32) -> (f32, f32) {
        if !self.enhanced {
            return (speed, accel);
        }
        let k = self.scale();
        ((speed as f64 * k) as f32, (accel as f64 * k) as f32)
    }

    /// 0x4b8c92a0: a peak rises instantly, holds, then falls with growing speed.
    fn peak_value(&mut self, v: i32, i: usize) -> i32 {
        let (speed, accel) = self.speeds(self.settings.peak_speed, self.settings.peak_accel);
        let hold = self.settings.peak_hold;
        if self.smooth() {
            // Held for `hold` frames' time, then the same fall a step at a time.
            let s = self.pace.step();
            let p = &mut self.peaks[i];
            if p.pos < v as f64 {
                p.pos = v as f64;
                if v < 1 {
                    p.speed = 0.0;
                } else {
                    p.held_t = 0.0;
                    p.speed = speed;
                }
                return v;
            }
            let old = p.pos;
            if (hold as f64) < p.held_t {
                p.pos -= p.speed as f64 * s;
                p.speed = (p.speed as f64 + accel as f64 * s) as f32;
                return old.max(0.0) as i32;
            }
            p.held_t += s;
            return old as i32;
        }
        let p = &mut self.peaks[i];
        if p.value < v {
            p.value = v;
            if v < 1 {
                p.speed = 0.0;
            } else {
                p.held = 0;
                p.speed = speed;
            }
            v
        } else {
            let old = p.value;
            if hold < p.held {
                p.value = old - ftol(p.speed as f64);
                p.speed = (accel as f64 + p.speed as f64) as f32;
                old.max(0)
            } else {
                p.held += 1;
                old
            }
        }
    }

    /// 0x4b8c985b: draws bar element `e` from the bottom; with trails, the older
    /// heights above it in fading colours. Returns the top drawn height.
    #[allow(clippy::too_many_arguments)]
    fn draw_bar(&mut self, dib: &mut Dib, ramp: &[u32; TRAIL], bg: u32, e: usize, x: Span, v: i32) -> i32 {
        let h = dib.height();
        let mut v = if v < 1 { -1 } else { v };
        if h - 1 <= v {
            v = h - 2;
        }
        if !self.trails {
            if v >= 0 {
                x.rect(dib, h - v, h, ramp[0]);
            }
            return v;
        }
        let mut k = self.ring;
        self.history[e * TRAIL + k] = v;
        let mut low = 0;
        for &c in ramp {
            let hv = self.history[e * TRAIL + k];
            if c == bg {
                break;
            }
            if low <= hv {
                x.rect(dib, h - hv, h - low, c);
                low = hv + 1;
            }
            k = (k + 1) % TRAIL;
            if k == self.ring {
                break;
            }
        }
        low - 1
    }

    /// 0x4b8c9942: draws peak element `e` as a line above the bar top `top`; with
    /// trails, older peaks first in fading colours.
    #[allow(clippy::too_many_arguments)]
    fn draw_peak(&mut self, dib: &mut Dib, ramp: &[u32; TRAIL], bg: u32, e: usize, x: Span, v: i32, top: i32) {
        let h = dib.height();
        let top = top.max(1);
        let v = if h <= v { -1 } else { v };
        let thick = self.scale();
        if !self.trails {
            if top <= v {
                x.line(dib, h - v, thick, ramp[0]);
            }
            return;
        }
        self.history[e * TRAIL + self.ring] = v;
        let mut k = self.ring;
        for &c in ramp.iter().rev() {
            k = (k + TRAIL - 1) % TRAIL;
            let slot = &mut self.history[e * TRAIL + k];
            if h <= *slot {
                *slot = -1;
            }
            if c != bg && top <= *slot {
                x.line(dib, h - *slot, thick, c);
            }
        }
    }

    /// 0x4b8c97d6: moves the trails down by `shift` and starts a new ring slot.
    fn advance_trails(&mut self, dib: &mut Dib, shift: i32) {
        if shift != 0 {
            let h = dib.height();
            for e in &mut self.history[..self.trail_elems * TRAIL] {
                if (0..h).contains(e) {
                    *e -= shift;
                }
            }
        }
        self.trails = true;
        self.ring = (self.ring + TRAIL - 1) % TRAIL;
        dib.fill(self.settings.background, true);
    }

    /// 0x4b8c9cad: `n` bars (fewer if they don't fit).
    fn draw_bars(&mut self, dib: &mut Dib, levels: &TimedLevel, n: i32) {
        let (w, h) = (dib.width(), dib.height());
        // Enhanced: the layout is the original's for a window of the same shape at
        // the reference scale, `lw` original pixels wide, drawn at `k` pixels each.
        let k = self.scale();
        let lw = if self.enhanced { (w as f64 / k) as i32 } else { w };
        let gap = self.settings.gap;
        let mut bw = self.settings.bar_width;
        if bw == 0 {
            bw = ((lw - (n - 1) * gap) / n).max(1);
        }
        let count = (lw / (bw + gap) + 1).min(n);
        let margin = (lw - (bw + gap) * count).max(0) >> 1;
        // The original compares with the requested count but stores the actual one,
        // so edges are rebuilt every frame when fewer bars fit (same edges: only
        // wasted work, so both modes compare like with like).
        if self.edges_for != count {
            self.make_edges(count);
            self.edges_for = count;
        }
        let stereo = self.channels > 1;
        let mut band = [[0u8; MAX_BARS]; 2];
        self.bands(&levels.frequency[0], &mut band[0], count as usize);
        if stereo {
            self.bands(&levels.frequency[1], &mut band[1], count as usize);
        }
        self.trail_elems = 2 * count as usize;
        let (ramp_bar, ramp_peak) = self.ramps();
        let bg = pixel_of(self.settings.background);
        let gain = self.settings.gain as f64;
        let scale = (1.0f32 / 255.0) as f64;
        // Smooth motion: a new jitter once a frame, not every render.
        let fresh_jitter = self.whole > 0;
        #[allow(clippy::needless_range_loop)] // indexes both channels' bands and the state
        for i in 0..count as usize {
            let height = |rng: &mut MsvcRand, held: &mut i32, b: u8| {
                let mut v = ftol((b as i32 * h) as f64 * scale * gain);
                if v > 0 {
                    if fresh_jitter {
                        *held = rng.rand() * 20 / 0x7fff - 10;
                    }
                    let jitter = *held;
                    v += if k == 1.0 { jitter } else { (jitter as f64 * k).round() as i32 };
                }
                v
            };
            let mut v = height(&mut self.rng, &mut self.jitter[2 * i], band[0][i]);
            if stereo {
                v = v.max(height(&mut self.rng, &mut self.jitter[2 * i + 1], band[1][i]));
            }
            let v = self.bar_value(v, i);
            let lx0 = (gap + bw) * i as i32 + margin;
            let x = if self.enhanced {
                // Edges straight from the layout, anti-aliased.
                Span { x0: 0, x1: 0, f: Some((lx0 as f64 * k, (lx0 + bw) as f64 * k)) }
            } else {
                Span { x0: lx0, x1: (lx0 + bw - 1).min(w - 1), f: None }
            };
            let top = self.draw_bar(dib, &ramp_bar, bg, 2 * i, x, v);
            if self.settings.peaks {
                let p = self.peak_value(v, i);
                self.draw_peak(dib, &ramp_peak, bg, 2 * i + 1, x, p, top);
            }
        }
    }

    /// 0x4b8c94b9: the left channel's waveform as connected lines across the
    /// window, at most 1024 samples.
    fn draw_scope(&self, dib: &mut Dib, levels: &TimedLevel) {
        let (w, h) = (dib.width(), dib.height());
        if self.enhanced {
            // All 1024 samples as one smooth line across the width, as the original
            // spreads them, at the original's line weight.
            let wave = &levels.waveform[0];
            let m = (w.min(h) >> 1) as f64;
            let y_off = (h as f64 - m) * 0.5;
            let pt = |i: usize| (i as f64 * w as f64 / 1023.0, wave[i] as f64 * m / 256.0 + y_off);
            let mut mask = raster::Mask::new(w, h);
            for i in 1..1024 {
                let ((x0, y0), (x1, y1)) = (pt(i - 1), pt(i));
                mask.line(x0, y0, x1, y1, self.scale());
            }
            mask.composite(dib, pixel_of(self.settings.bar_color));
            return;
        }
        let wave = &levels.waveform[0];
        let color = pixel_of(self.settings.bar_color);
        let m = w.min(h) >> 1;
        let scale = (m as f64 * 0.00390625) as f32 as f64;
        let y_off = (h >> 1) - (m >> 1);
        let y_of = |s: u8| ftol(s as f64 * scale) + y_off;
        let mut y_prev = y_of(wave[0]);
        if w <= 1024 {
            let step = (1024.0 / w as f64 * 0.0009765625) as f32;
            let mut acc = 0.0f32;
            for x in 1..w {
                let sum = step as f64 + acc as f64;
                acc = sum as f32;
                let i = -ftol(sum * -1024.0);
                let y = y_of(wave[i as usize]);
                dib.line(x - 1, y_prev, x, y, color);
                y_prev = y;
            }
        } else {
            let wf = w as f32 as f64;
            let mut x_prev = 0;
            for (i, &s) in wave.iter().enumerate().skip(1) {
                let x = ftol(i as f64 * 0.0009765625 * wf);
                let y = y_of(s);
                dib.line(x_prev, y_prev, x, y, color);
                (x_prev, y_prev) = (x, y);
            }
        }
    }

    /// 0x4b8c9419: the left channel's waveform as one dot per column, columns
    /// 1..min(width, 1024).
    fn draw_dots(&self, dib: &mut Dib, levels: &TimedLevel) {
        let (w, h) = (dib.width(), dib.height());
        let color = pixel_of(self.settings.bar_color);
        if self.enhanced {
            // Columns 1..1023 of the original's 1024, spread across the width, as
            // round dots of the original's size.
            let k = self.scale();
            for (i, &s) in levels.waveform[0].iter().enumerate().skip(1) {
                let v = s as i32 - 128;
                let y = (v as f64 / 128.0 * (h - 1) as f64 + h as f64 / 2.0).clamp(0.0, h as f64 - 1.0) + 0.5;
                raster::disc(dib, (i as f64 + 0.5) * w as f64 / 1024.0, y, k, color);
            }
            return;
        }
        for x in 1..w.min(1024) {
            let v = levels.waveform[0][x as usize] as i32 - 128;
            let mut y = ftol(v as f64 * 0.0078125 * (h - 1) as f64) + h / 2;
            if y < 0 {
                y = 0;
            } else if h <= y {
                y = h - 1;
            }
            dib.set_pixel(x, y, color);
        }
    }

    /// Smooth motion's [`begin_frame`](Self::begin_frame): the trails move down by
    /// their pixel a frame spread over the renders, and take a new slot once a frame.
    fn begin_render_smooth(&mut self, dib: &mut Dib) {
        let s = &self.settings;
        let (w, h) = (dib.width(), dib.height());
        if w < h * w && s.fade_step != 0xff && s.fade != 0 && matches!(s.fade, 1..=4) {
            if s.fade != 4 {
                self.shift_acc += self.pace.of(self.px(1) as f64);
                let shift = self.shift_acc.floor();
                self.shift_acc -= shift;
                if shift > 0.0 {
                    for e in &mut self.history[..self.trail_elems * TRAIL] {
                        if (0..h).contains(e) {
                            *e -= shift as i32;
                        }
                    }
                }
            }
            for _ in 0..self.whole.min(TRAIL as u32) {
                self.ring = (self.ring + TRAIL - 1) % TRAIL;
            }
            self.trails = true;
        }
        dib.fill(self.settings.background, true);
    }

    /// 0x4b8c9a1c: clears the surface, starting a trail step when trails are on.
    fn begin_frame(&mut self, dib: &mut Dib) {
        let s = &self.settings;
        let (w, h) = (dib.width(), dib.height());
        if w < h * w && s.fade_step != 0xff && s.fade != 0 {
            match s.fade {
                1..=3 => {
                    let shift = self.px(1);
                    self.advance_trails(dib, shift)
                }
                4 => self.advance_trails(dib, 0),
                _ => {}
            }
        } else {
            dib.fill(s.background, true);
        }
    }
}

impl Visualization for Bars {
    fn title(&self) -> &str {
        "Bars and Waves"
    }

    /// `Render` (0x4b8ca1df) into a non-window DC of the output's size.
    fn render(&mut self, levels: &TimedLevel) {
        let (w, h) = (self.out.width(), self.out.height());
        if w == 0 || h == 0 {
            return;
        }
        if levels.state == PlayState::Stopped {
            self.out.pixels_mut().fill(pixel_of(self.settings.background) & 0xffffff);
            return;
        }
        let smooth = self.smooth();
        let skip = levels.state == PlayState::Paused || (!smooth && levels.time_stamp == self.last_time);
        let mut dib = match self.dib.take() {
            Some(d) if (d.width(), d.height()) == (w as i32, h as i32) => d,
            _ => {
                let mut d = Dib::new(w, h);
                self.reset_trails();
                d.fill(self.settings.background, true);
                d
            }
        };
        if !skip {
            self.whole = self.pace.tick();
            if smooth {
                self.begin_render_smooth(&mut dib);
            } else {
                self.whole = 1;
                self.begin_frame(&mut dib);
            }
            match self.settings.mode {
                0 => self.draw_bars(&mut dib, levels, 20),
                1 => self.draw_bars(&mut dib, levels, 50),
                2 => self.draw_bars(&mut dib, levels, 1024),
                3 => self.draw_scope(&mut dib, levels),
                4 => self.draw_dots(&mut dib, levels),
                _ => {}
            }
            self.last_time = levels.time_stamp;
        }
        dib.present(&mut self.out);
        self.dib = Some(dib);
    }

    fn frame(&self) -> &Surface {
        &self.out
    }

    fn resize(&mut self, width: usize, height: usize) {
        self.set_size(width, height);
    }

    /// Enhanced Bars and Waves: the layout of a window of the same shape at 384×288
    /// scale (bar and gap widths, fall speeds, trail steps, line and peak thickness,
    /// jitter), drawn at full resolution; the first frame is not skipped.
    fn set_enhanced(&mut self, on: bool) -> bool {
        if self.enhanced != on {
            self.enhanced = on;
            // The original skips a first frame stamped 0 ("last time" starts at 0).
            if on {
                self.last_time = i64::MIN;
            }
            // Heights, trails and peaks are in pixels of the old scale.
            self.bars.fill(Falling::default());
            self.peaks.fill(Falling::default());
            self.reset_trails();
        }
        true
    }

    fn enhanced(&self) -> bool {
        self.enhanced
    }

    fn set_step(&mut self, step: f64) -> bool {
        self.pace.set(step);
        true
    }

    fn preset_names(&self) -> &[&'static str] {
        &PRESETS
    }

    fn current_preset(&self) -> usize {
        self.preset as usize
    }

    fn select_preset(&mut self, index: usize) -> bool {
        i32::try_from(index).is_ok_and(|i| self.set_preset(i))
    }

    /// The property interface's settings.
    fn params(&self) -> Vec<Param> {
        use params::Kind::*;
        let f = |min, max| Float { min, max };
        let i = |min, max| Int { min, max };
        vec![
            Param::new("mode", "Mode", "Bars", Choice(&["20 bars", "50 bars", "1024 bars", "Scope", "Dots"])),
            Param::new("bar_width", "Bar width (0 fits)", "Bars", i(0, 64)),
            Param::new("gap", "Gap", "Bars", i(0, 32)),
            Param::new("gain", "Gain", "Bars", f(0.0, 4.0)),
            Param::new("bar_speed", "Fall speed", "Bars", f(0.0, 20.0)),
            Param::new("bar_accel", "Fall acceleration", "Bars", f(0.0, 2.0)),
            Param::new("peaks", "Peaks", "Peaks", Bool),
            Param::new("peak_hold", "Hold (frames)", "Peaks", i(0, 120)),
            Param::new("peak_speed", "Fall speed", "Peaks", f(0.0, 20.0)),
            Param::new("peak_accel", "Fall acceleration", "Peaks", f(0.0, 2.0)),
            Param::new(
                "fade",
                "Trails",
                "Trails",
                Choice(&["None", "Falling", "Falling (2)", "Falling (3)", "In place"]),
            ),
            Param::new("fade_step", "Colour step (255: off)", "Trails", i(0, 255)),
            Param::new("background", "Background", "Colours", Color),
            Param::new("bar_color", "Bars", "Colours", Color),
            Param::new("peak_color", "Peaks", "Colours", Color),
        ]
    }

    fn param(&self, index: usize) -> Option<f64> {
        let s = &self.settings;
        Some(match index {
            0 => s.mode as f64,
            1 => s.bar_width as f64,
            2 => s.gap as f64,
            3 => s.gain as f64,
            4 => s.bar_speed as f64,
            5 => s.bar_accel as f64,
            6 => s.peaks as u8 as f64,
            7 => s.peak_hold as f64,
            8 => s.peak_speed as f64,
            9 => s.peak_accel as f64,
            10 => s.fade as f64,
            11 => s.fade_step as f64,
            12 => s.background as f64,
            13 => s.bar_color as f64,
            14 => s.peak_color as f64,
            _ => return None,
        })
    }

    fn set_param(&mut self, index: usize, value: f64) -> bool {
        let Some(v) = self.params().get(index).and_then(|p| p.clamp(value)) else { return false };
        self.unedited.get_or_insert_with(|| self.settings.clone());
        let s = &mut self.settings;
        match index {
            0 => s.mode = v as i32,
            1 => s.bar_width = v as i32,
            2 => s.gap = v as i32,
            3 => s.gain = v as f32,
            4 => s.bar_speed = v as f32,
            5 => s.bar_accel = v as f32,
            6 => s.peaks = v != 0.0,
            7 => s.peak_hold = v as i32,
            8 => s.peak_speed = v as f32,
            9 => s.peak_accel = v as f32,
            10 => s.fade = v as i32,
            11 => s.fade_step = v as i32,
            12 => s.background = v as u32,
            13 => s.bar_color = v as u32,
            14 => s.peak_color = v as u32,
            _ => return false,
        }
        // The trails hold colours of the old settings.
        if matches!(index, 0 | 10..=14) {
            self.reset_trails();
        }
        true
    }
}

/// A bar's columns: the original's inclusive pixel columns, or in enhanced mode
/// its exact edges, drawn anti-aliased.
#[derive(Clone, Copy)]
struct Span {
    x0: i32,
    x1: i32,
    f: Option<(f64, f64)>,
}

impl Span {
    /// Rows `top..=bottom` (clipped).
    fn rect(&self, dib: &mut Dib, top: i32, bottom: i32, c: u32) {
        match self.f {
            None => dib.fill_rect(self.x0, top, self.x1, bottom, c),
            Some((a, b)) => raster::fill_rect(dib, a, top as f64, b, (bottom + 1) as f64, c),
        }
    }

    /// A peak at row `y`: the original's one-pixel line, or `thick` rows.
    fn line(&self, dib: &mut Dib, y: i32, thick: f64, c: u32) {
        match self.f {
            None => dib.hline(self.x0, self.x1, y, c),
            Some((a, b)) => {
                if (0..dib.height()).contains(&y) {
                    raster::fill_rect(dib, a, y as f64, b, y as f64 + thick, c);
                }
            }
        }
    }
}

/// 0x4b8c9629: moves each channel of `c` toward `target` by `step`, without
/// overshooting. The top byte is dropped.
fn fade_toward(c: u32, target: u32, step: i32) -> u32 {
    let mut out = 0;
    for sh in [0, 8, 16] {
        let (a, t) = ((c >> sh & 0xff) as i32, (target >> sh & 0xff) as i32);
        let v = if a < t { (a + step).min(t) } else { (a - step).max(t) };
        out |= ((v & 0xff) as u32) << sh;
    }
    out
}

/// The byte-dB to linear power table (0x4b9cb000). It is `10^(8i/255)` written out
/// to 7 significant digits, except that 23 entries are 1–2 ulps off that.
fn power_table() -> [f32; 256] {
    const EXCEPTIONS: [(usize, u32); 23] = [
        (19, 0x407c7f91),
        (21, 0x4091df5f),
        (23, 0x40a88bcc),
        (26, 0x40d15513),
        (27, 0x40e1037b),
        (45, 0x41ce7809),
        (61, 0x42a3f774),
        (90, 0x4426856c),
        (92, 0x4440677a),
        (98, 0x44946527),
        (107, 0x450e260c),
        (122, 0x45d20a1f),
        (129, 0x462e21d7),
        (148, 0x472bc00d),
        (154, 0x47847726),
        (173, 0x4882a74a),
        (177, 0x48ae6d0d),
        (204, 0x4a19503c),
        (217, 0x4ac40fda),
        (220, 0x4af381b6),
        (241, 0x4c0ac0f0),
        (251, 0x4c8ede9e),
        (253, 0x4ca51390),
    ];
    let mut t = [0.0f32; 256];
    for (i, v) in t.iter_mut().enumerate().skip(1) {
        let exact = 10f64.powf(i as f64 * 8.0 / 255.0);
        *v = format!("{exact:.6e}").parse::<f64>().unwrap() as f32;
    }
    for (i, bits) in EXCEPTIONS {
        t[i] = f32::from_bits(bits);
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_table_known_entries() {
        let t = power_table();
        assert_eq!(t[0], 0.0);
        assert_eq!(t[1], 1.074_911);
        assert_eq!(t[255], 1.0e8);
        assert_eq!(t[19].to_bits(), 0x407c7f91);
    }

    #[test]
    fn fade_toward_clamps() {
        assert_eq!(fade_toward(0xff2020, 0, 20), 0xeb0c0c);
        assert_eq!(fade_toward(0x0a0a0a, 0, 20), 0);
        assert_eq!(fade_toward(0, 0xffffff, 0x80), 0x808080);
    }
}
