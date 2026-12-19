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
mod particles;

use canvas::{Canvas, Mode, gradient};
use particles::{Kind, Particles};

use crate::surface::Surface;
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
    /// +0x123b8: seconds per colour cycle.
    period: f64,
}

impl Circles {
    fn new() -> Self {
        Self { layer: Layer::default(), canvas: Canvas::default(), pal: [Vec::new(), Vec::new()], period: 120.0 }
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

    /// 0x4b8d1415.
    fn render(&mut self, t: &mut Canvas, a: &Audio) {
        let c = &mut self.canvas;
        c.match_size(t);
        c.mode = Mode::Average;
        t.fade = 4;
        t.blur_into(c);
        let inv = 1.0 / self.period;
        let time = self.layer.time;
        let c0 = self.pal[0][(ftol(inv * time * 1024.0) & 0x3ff) as usize];
        let c1 = self.pal[1][(ftol(inv * time * 1126.4) & 0x3ff) as usize];
        circle(c, a, 0.35, 0.5, 0.25, 0, c0);
        circle(c, a, 0.35, 0.5, 0.255, 0, c0);
        circle(c, a, 0.65, 0.5, 0.25, 1, c1);
        circle(c, a, 0.65, 0.5, 0.255, 1, c1);
        c.zoom_into(t, 1.05);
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
    fn render(&mut self, t: &mut Canvas, a: &Audio) {
        let c = &mut self.canvas;
        c.match_size(t);
        c.mode = Mode::Add;
        t.fade = 4;
        t.blur_into(c);
        wave_line(c, a, 0.5, 0.25, 1.0, 0.5, 0, 0xffa00000);
        wave_line(c, a, 0.5, 0.26, 1.0, 0.5, 0, 0xffa00000);
        wave_line(c, a, 0.5, 0.75, 1.0, 0.5, 1, 0xff0000a0);
        wave_line(c, a, 0.5, 0.74, 1.0, 0.5, 1, 0xff0000a0);
        c.zoom_into(t, 1.03);
    }
}

/// Vox (vtable 0x4b8cea58): draws straight into the main canvas.
fn vox(t: &mut Canvas, a: &Audio) {
    t.mode = Mode::Set;
    spectrum(t, a, 0.5, 0.5, 1.0, 1.0, 0xffffa000, 0xffffff00);
    t.fade = 4;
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
        }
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
        true
    }

    /// 0x4b8cda18: copies the levels and measures the frame time in seconds.
    fn take_levels(&mut self, levels: &TimedLevel) -> f64 {
        let b = &mut self.audio.bytes;
        for ch in 0..2 {
            let src = if self.channels == 1 { 0 } else { ch };
            b[ch * 1024..][..1024].copy_from_slice(&levels.frequency[src]);
            b[2048 + ch * 1024..][..1024].copy_from_slice(&levels.waveform[src]);
        }
        let now = self.clock.take().unwrap_or((levels.time_stamp / 10_000) as u32);
        let last = self.last_tick.replace(now).unwrap_or(now);
        let d = now.wrapping_sub(last) as i32;
        let mut dt = d as f64;
        if d < 0 {
            dt += 4294967296.0;
        }
        dt *= 0.001;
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
        let (t, a, level) = (&mut self.target, &self.audio, self.level);
        let w = t.w;
        match self.effect {
            0 => {
                if begin(&mut self.circles.layer) {
                    self.circles.init();
                }
                self.circles.render(t, a);
                self.circles.layer.time += dt;
            }
            1 => {
                begin(&mut self.lines.layer);
                self.lines.render(t, a);
                self.lines.layer.time += dt;
            }
            2 => {
                begin(&mut self.vox);
                vox(t, a);
                self.vox.time += dt;
            }
            e @ 3..=5 => {
                let (layer, p) = &mut self.particles[e as usize - 3];
                if begin(layer) {
                    p.init(w);
                }
                p.render(t, level, dt, &mut self.rng);
                layer.time += dt;
            }
            _ => {}
        }
        self.frame_border();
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
        let (w, h) = (self.target.w as usize, self.target.h as usize);
        for y in 0..h {
            let src = &self.target.px[(h - 1 - y) * w..][..w];
            for (d, s) in self.out.row_mut(y).iter_mut().zip(src) {
                *d = if self.black { 0 } else { s & 0xffffff };
            }
        }
    }
}

impl Visualization for Plenoptic {
    fn title(&self) -> &str {
        "Plenoptic"
    }

    /// `Render` (0x4b8ce422).
    fn render(&mut self, levels: &TimedLevel) {
        let dt = self.take_levels(levels);
        self.black = false;
        match levels.state {
            PlayState::Playing => {
                self.fade_frames = 0x40;
                self.step(dt);
            }
            _ if self.fade_frames < 1 => self.black = true,
            _ => {
                self.fade_frames -= 1;
                self.target.blur_in_place();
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

    fn current_preset(&self) -> usize {
        self.preset as usize
    }

    fn select_preset(&mut self, index: usize) -> bool {
        i32::try_from(index).is_ok_and(|i| self.set_preset(i))
    }
}
