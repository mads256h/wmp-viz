//! Spikes (`wmp.dll`), see `docs/re/wmp-spikes.md`.
//!
//! 256 rays over half a circle, mirrored, whose lengths follow the first 256
//! waveform samples. Field comments give the original's offsets from the object
//! (property interface at +0, `IWMPEffects` at +4).

use super::dib::pixel_of;
use crate::surface::Surface;
use crate::x87::{fcos, fsin, ftol};
use crate::{PlayState, TimedLevel, Visualization};

/// The angle step, `fadd qword [0x4b8d3f90]`: π/256 a few ulps short.
const STEP: u64 = 0x3f8921fb54442d11;
const RAYS: usize = 256;
/// Enhanced mode: the size whose pixels the original's 1-pixel rays and dots are.
const REFERENCE: (f64, f64) = (384.0, 288.0);

pub const PRESETS: [&str; 2] = ["Spike", "Amoeba"];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// +0x2538 background, +0x2540 ray `COLORREF`s.
    pub background: u32,
    pub color: u32,
    /// +0x2534: how far a ray shrinks per frame.
    pub decay: f32,
    /// +0x254c: draw only the rays' end points.
    pub dots: bool,
}

impl Default for Settings {
    /// The constructor's values (0x4b8d437a).
    fn default() -> Self {
        Self { background: 0, color: 0x10, decay: 3.0, dots: false }
    }
}

pub struct Spikes {
    pub settings: Settings,
    preset: i32,
    /// +0x1c, from `MediaInfo`.
    channels: i32,
    /// +0x534: per channel and sample, the falling level (starts at 64).
    level: Vec<[f32; 1024]>,
    /// +0x2558: the last frame's time stamp.
    last_time: i64,
    out: Surface,
    /// Enhanced mode (see [`Visualization::set_enhanced`]).
    enhanced: bool,
}

impl Spikes {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            settings: Settings::default(),
            preset: 0,
            channels: 0,
            level: vec![[64.0; 1024]; 2],
            last_time: 0,
            out: Surface::new(width, height),
            enhanced: false,
        }
    }

    /// `MediaInfo`: the channel count.
    pub fn media_info(&mut self, channels: i32) {
        self.channels = channels;
    }

    pub fn set_size(&mut self, width: usize, height: usize) {
        if (self.out.width(), self.out.height()) != (width, height) {
            self.out = Surface::new(width, height);
        }
    }

    /// `SetCurrentPreset` (0x4b8d344f).
    pub fn set_preset(&mut self, preset: i32) -> bool {
        let s = &mut self.settings;
        match preset {
            0 => (s.dots, s.decay, s.color) = (false, 3.0, 0x000001), // "#010000"
            1 => (s.dots, s.decay, s.color) = (true, 2.0, 0x10ff10),  // "#10FF10"
            _ => return false,
        }
        s.background = 0;
        self.preset = preset;
        true
    }

    /// 0x4b8d3296: sample `i` of channel `ch` halved, jumping up at once and falling
    /// by `decay` per frame, but at least 64 (the middle) while falling. A repeated
    /// frame returns the stored level unfloored.
    /// Enhanced: the level stops falling at the floor, and repeated frames are
    /// floored too.
    fn value(&mut self, levels: &TimedLevel, skip: bool, i: usize, ch: usize) -> i32 {
        let enhanced = self.enhanced;
        let stored = &mut self.level[ch][i];
        if skip {
            let r = ftol(*stored as f64);
            return if enhanced { r.max(64) } else { r };
        }
        let v = (levels.waveform[ch][i] >> 1) as i32;
        if (v as f32) > *stored {
            *stored = v as f32;
            return v;
        }
        let r = ftol(*stored as f64);
        *stored -= self.settings.decay;
        if enhanced {
            *stored = stored.max(64.0);
        }
        r.max(64)
    }

    /// The ray colour: each non-zero channel of the colour becomes
    /// `channel − 180 + 4·level`, capped at 255 but not floored (it wraps).
    /// Enhanced: floored at 0 too, so the colour fades in instead of wrapping.
    fn color(&self, v: i32) -> u32 {
        let c = self.settings.color;
        let floor = self.enhanced;
        let ch = |sh: u32| {
            let x = (c >> sh & 0xff) as i32;
            let mut y = if x == 0 { 0 } else { x - 180 + v * 4 };
            if floor {
                y = y.max(0);
            }
            (if y >= 255 { 255 } else { y } & 0xff) as u32
        };
        pixel_of(ch(16) << 16 | ch(8) << 8 | ch(0))
    }
}

/// 0x4b8d332a: one pixel, unchecked (callers stay inside).
fn plot(s: &mut Surface, x: i32, y: i32, c: u32) {
    s.row_mut(y as usize)[x as usize] = c;
}

/// Enhanced mode's pixel: a `t`×`t` square, clipped.
fn plot_thick(s: &mut Surface, x: i32, y: i32, t: i32, c: u32) {
    let (w, h) = (s.width() as i32, s.height() as i32);
    let o = t / 2;
    for yy in (y - o).max(0)..(y - o + t).min(h) {
        let row = s.row_mut(yy as usize);
        for xx in (x - o).max(0)..(x - o + t).min(w) {
            row[xx as usize] = c;
        }
    }
}

/// Enhanced mode's ray: the original's line from the centre, `t` pixels wide
/// across its major axis.
fn ray_thick(s: &mut Surface, x0: i32, y0: i32, x1: i32, y1: i32, t: i32, c: u32) {
    let (w, h) = (s.width() as i32, s.height() as i32);
    let x1 = x1.min(w - 1).max(0);
    let y1 = y1.min(h - 1).max(0);
    let (dx, dy) = (x1 - x0, y1 - y0);
    let n = dx.abs().max(dy.abs()).max(1);
    let o = t / 2;
    let x_major = dx.abs() >= dy.abs();
    for i in 0..=n {
        let x = x0 + (2 * dx * i + n * dx.signum()) / (2 * n);
        let y = y0 + (2 * dy * i + n * dy.signum()) / (2 * n);
        if x_major {
            for yy in (y - o).max(0)..(y - o + t).min(h) {
                s.row_mut(yy as usize)[x as usize] = c;
            }
        } else {
            let row = s.row_mut(y as usize);
            for xx in (x - o).max(0)..(x - o + t).min(w) {
                row[xx as usize] = c;
            }
        }
    }
}

/// 0x4b8d36d0: a line from the centre, its end clamped to the surface.
fn ray(s: &mut Surface, x0: i32, y0: i32, x1: i32, y1: i32, c: u32) {
    let (w, h) = (s.width() as i32, s.height() as i32);
    let x1 = x1.min(w - 1).max(0);
    let y1 = y1.min(h - 1).max(0);
    let (dx, dy) = (x1 - x0, y1 - y0);
    let (ax, ay) = (dx.abs(), dy.abs());
    let (sx, sy) = (dx.signum(), dy.signum());
    let (mut x, mut y) = (x0, y0);
    plot(s, x, y, c);
    if ax < ay {
        let mut e = ax >> 1;
        for _ in 0..ay {
            e += ax;
            if ay <= e {
                e -= ay;
                x += sx;
            }
            y += sy;
            plot(s, x, y, c);
        }
    } else {
        let mut e = ay >> 1;
        for _ in 0..ax {
            e += ay;
            if ax <= e {
                e -= ax;
                y += sy;
            }
            x += sx;
            plot(s, x, y, c);
        }
    }
}

impl Spikes {
    /// Enhanced mode: rays and dots `k` pixels wide, `k = min(w/384, h/288)`, and
    /// the rays offset by half a step, so mono draws both horizontal rays and stereo
    /// leaves no gap.
    fn render_enhanced(&mut self, levels: &TimedLevel, skip: bool, out: &mut Surface) {
        let (w, h) = (out.width() as i32, out.height() as i32);
        let (cx, cy, m) = (w / 2, h / 2, w.min(h));
        let k = (w as f64 / REFERENCE.0).min(h as f64 / REFERENCE.1);
        let t = (k.round() as i32).max(1);
        let dots = self.settings.dots;
        let step = std::f64::consts::PI / RAYS as f64;
        for i in 0..RAYS {
            let a = (i as f64 + 0.5) * step;
            let chans: &[(usize, f64)] = if self.channels > 1 { &[(0, 1.0), (1, -1.0)] } else { &[(0, 1.0)] };
            for &(ch, sign) in chans {
                let v = self.value(levels, skip, i, ch);
                let c = self.color(v);
                let r = (m * v) as f64 / 256.0;
                let x = (a.cos() * r).round() as i32 + cx;
                let dy = (a.sin() * r).round() as i32;
                let ys: &[i32] = if self.channels > 1 { &[cy - (sign as i32) * dy] } else { &[cy - dy, cy + dy] };
                for &y in ys {
                    if dots {
                        plot_thick(out, x, y, t, c);
                    } else {
                        ray_thick(out, cx, cy, x, y, t, c);
                    }
                }
            }
        }
    }
}

impl Visualization for Spikes {
    fn title(&self) -> &str {
        "Spikes"
    }

    /// `Render` (0x4b8d3813).
    fn render(&mut self, levels: &TimedLevel) {
        let (w, h) = (self.out.width() as i32, self.out.height() as i32);
        if w == 0 || h == 0 {
            return;
        }
        let bg = pixel_of(self.settings.background);
        if levels.state == PlayState::Stopped {
            self.out.pixels_mut().fill(bg & 0xffffff);
            return;
        }
        // A repeated or paused frame is still drawn, from the stored levels.
        let skip = levels.state == PlayState::Paused || levels.time_stamp == self.last_time;
        let mut out = std::mem::replace(&mut self.out, Surface::new(0, 0));
        out.pixels_mut().fill(bg);
        let (cx, cy, m) = (w / 2, h / 2, w.min(h));
        let dots = self.settings.dots;
        if self.enhanced {
            self.render_enhanced(levels, skip, &mut out);
            self.last_time = levels.time_stamp;
            self.out = out;
            return;
        }
        let draw = |out: &mut Surface, x: i32, y: i32, c: u32| {
            if dots { plot(out, x, y, c) } else { ray(out, cx, cy, x, y, c) }
        };
        let step = f64::from_bits(STEP);
        let mut a = 0.0f64;
        for i in 0..RAYS {
            if self.channels > 1 {
                // Left channel above the centre line, right channel below.
                for (ch, angle) in [(0, a), (1, -a)] {
                    let v = self.value(levels, skip, i, ch);
                    let c = self.color(v);
                    let r = ((m * v) >> 8) as f64;
                    let x = ftol(fcos(angle).fmul(r)) + cx;
                    let y = cy - ftol(fsin(angle).fmul(r));
                    draw(&mut out, x, y, c);
                }
            } else {
                let v = self.value(levels, skip, i, 0);
                let c = self.color(v);
                let r = ((m * v) >> 8) as f64;
                let s = ftol(-fsin(a).fmul(r));
                let x = ftol(fcos(a).fmul(r)) + cx;
                draw(&mut out, x, cy + s, c);
                draw(&mut out, x, cy - s, c);
            }
            a += step;
        }
        self.last_time = levels.time_stamp;
        self.out = out;
    }

    fn frame(&self) -> &Surface {
        &self.out
    }

    fn resize(&mut self, width: usize, height: usize) {
        self.set_size(width, height);
    }

    /// Enhanced Spikes: see `render_enhanced`; and the level fixes (`value`,
    /// `color`): no colour wrap, decay stops at the floor, repeated frames floored.
    fn set_enhanced(&mut self, on: bool) -> bool {
        self.enhanced = on;
        true
    }

    fn enhanced(&self) -> bool {
        self.enhanced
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
}
