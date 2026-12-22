//! Drawing helpers shared by the foreground effects: colour transitions
//! (`CTColor`), waveform level scaling (`CTLevelScale`), the line plotter
//! (`CTLineRender`) and the waveform renderer (`CTWaveformRender`).
//! See `docs/re/alchemy-wonderwave.md`.

use super::hi::Place;
use super::random::safe_mod;
use super::render_data::Target;
use crate::x87::{Ext, fcos, fpatan, fsin, ftol, round_float};
use crate::{Rand, Surface, TimedLevel};

/// `float` pi/2 and pi as the originals store them.
const HALF_PI_F32: f64 = 1.5707963705062866;
const PI_F32: f64 = 3.1415927410125732;

/// `CTColor::RandomColor` (0x4b0dc077): three `rand()`s for R, G, B.
pub fn random_color(rng: &mut dyn Rand) -> u32 {
    let r = rng.rand() as u32 & 0xff;
    let g = rng.rand() as u32 & 0xff;
    let b = rng.rand() as u32 & 0xff;
    r << 16 | g << 8 | b
}

/// `CTColor::InterpolateRGB` (0x4b0dbfe7): `c1 + (c2 − c1) * t` per channel,
/// each step through a `float` and `RoundFloat`, the sum wrapping in 8 bits.
/// The top byte of the result is 0.
pub fn interpolate_rgb(c1: u32, c2: u32, t: f32) -> u32 {
    let mut out = 0;
    for shift in [16, 8, 0] {
        let a = (c1 >> shift) & 0xff;
        let d = ((c2 >> shift) & 0xff) as i32 - a as i32;
        let v = (d as f64 * t as f64) as f32;
        out |= ((a as u8).wrapping_add(round_float(v) as u8) as u32) << shift;
    }
    out
}

/// The inline `RoundFloat` the compiler emits on a register value: like
/// [`round_float`] but without the store to `float` first.
#[inline]
fn round_f64(v: f64) -> i32 {
    if v > 0.0 { ftol(v + 0.5) } else { ftol(v - 0.5) }
}

/// `CTColor` (0x24 bytes): a colour easing from one value to another with a
/// quarter sine, then either bouncing back (`count` > 1) or heading for a new
/// random colour.
#[derive(Clone, Debug)]
pub struct Color {
    /// `+0x00`
    pub current: u32,
    /// `+0x04`, `+0x08`
    pub from: u32,
    pub to: u32,
    /// `+0x0c`, `+0x10`: step and steps per transition.
    pub counter: i32,
    pub length: i32,
    /// `+0x14`: when a transition ends, go back the other way.
    pub ping_pong: bool,
    /// `+0x18`: number of transitions `length` was divided into.
    pub count: i32,
    /// `+0x1c`: without ping-pong, start a transition to a random colour.
    pub auto_random: bool,
    /// `+0x20`: random transition lengths are `1..=max_length`.
    pub max_length: i32,
}

impl Color {
    /// `CTColor::CTColor` (0x4b0dc612): two random colours, six `rand()`s.
    pub fn new(rng: &mut dyn Rand) -> Self {
        let from = random_color(rng);
        let to = random_color(rng);
        Self {
            current: from,
            from,
            to,
            counter: 0,
            length: 0,
            ping_pong: false,
            count: 1,
            auto_random: true,
            max_length: 100,
        }
    }

    /// `CTColor::SetupColorTransition` (0x4b0dc09d). A `length` below 1 picks a
    /// random one.
    pub fn setup(&mut self, from: u32, to: u32, length: i32, count: i32, rng: &mut dyn Rand) {
        self.counter = 0;
        let mut length = length;
        if length < 1 {
            length = safe_mod(rng.rand(), self.max_length) + 1;
        }
        self.length = length;
        self.count = count;
        self.ping_pong = count > 1;
        if self.ping_pong {
            self.length = length / count;
        }
        self.current = from;
        self.from = from;
        self.to = to;
    }

    /// `CTColor::AdvanceColorTransition` (0x4b0dc0f6).
    pub fn advance(&mut self, rng: &mut dyn Rand) {
        self.counter += 1;
        if self.counter > self.length {
            if self.ping_pong {
                let (from, to) = (self.to, self.from);
                self.setup(from, to, self.count * self.length, self.count, rng);
            } else if self.auto_random {
                // Argument evaluation order: the length's rand() comes first.
                let length = safe_mod(rng.rand(), self.max_length);
                let to = random_color(rng);
                self.setup(self.current, to, length, 1, rng);
            }
        } else {
            let t = fsin(self.counter as f64 / self.length as f64 * HALF_PI_F32).to_f32();
            self.current = interpolate_rgb(self.from, self.to, t);
        }
    }
}

/// `CTLevelScale` (0x1c bytes): waveform samples along a line, scaled and windowed.
#[derive(Clone, Debug)]
pub struct LevelScale {
    /// `+0x00`
    pub points: i32,
    /// `+0x04`: amplitude in pixels at full scale.
    pub amplitude: i32,
    /// `+0x08`: the second half of the points mirrors the first.
    pub mirror: bool,
    /// `+0x0c`: 0 left, 1 right, 2 average of both.
    pub channel: i32,
    /// `+0x10`: 0 `|sin|` window with `frequency` half periods, 1 triangle, else none.
    pub window: i32,
    /// `+0x14`
    pub frequency: i32,
}

impl Default for LevelScale {
    /// `CTLevelScale::CTLevelScale` (0x4b0dc179).
    fn default() -> Self {
        Self { points: 100, amplitude: 50, mirror: true, channel: 2, window: 0, frequency: 2 }
    }
}

impl LevelScale {
    /// `CTLevelScale::SetupLevelsMode` (0x4b0dc1a3).
    pub fn setup(&mut self, points: i32, amplitude: i32, window: i32, frequency: i32) {
        self.points = points;
        self.amplitude = amplitude;
        self.window = window;
        self.frequency = frequency;
    }

    /// `CTLevelScale::GetLevel` (0x4b0dc1c8): offset of point `i` from the line.
    pub fn get_level(&self, levels: &TimedLevel, i: i32) -> f64 {
        let mut idx = i;
        if self.mirror && self.points / 2 < i {
            idx = self.points / 2 * 2 - i;
        }
        let w = &levels.waveform;
        let v = match self.channel {
            0 => w[0][idx as usize] as f64,
            1 => w[1][idx as usize] as f64,
            2 => (w[1][idx as usize] as i32 + w[0][idx as usize] as i32) as f64 * 0.5,
            _ => 0.0,
        };
        let v = self.amplitude as f64 * 0.0078125 * (v - 128.0);
        match self.window {
            0 => {
                let x = i as f64 / self.points as f64 * self.frequency as f64 * PI_F32;
                let mut s = fsin(x);
                if s.hi < 0.0 {
                    s = Ext { hi: -s.hi, lo: -s.lo };
                }
                s.fmul(v)
            }
            1 => {
                let half = self.points >> 1;
                let k = if i < half { i } else { half * 2 - i };
                k as f64 / half as f64 * v
            }
            _ => v,
        }
    }
}

/// `CTLineRender`: plots lines into a surface, blending each point with the
/// current colour and (in mode 2) blurring around it.
#[derive(Clone, Debug)]
pub struct LineRender {
    /// `+0x00`: distance from the edges that lines are clipped to.
    pub margin: i32,
    /// `+0x04`, `+0x08`: `height − margin`, `width − margin`.
    pub max_y: i32,
    pub max_x: i32,
    /// `+0x0c`
    pub color: Color,
    /// `+0x30`: don't advance `color` after each point.
    pub hold_color: bool,
    /// `+0x34`: 0 faint dot, 1 dot with a soft cross, 2 bright cross, blurred.
    pub mode: i32,
    /// `+0x3c`: how much of the old pixel the arms of the mode-2 cross keep.
    pub blend: f32,
}

impl LineRender {
    /// `CTLineRender::CTLineRender` (0x4b0dc64c).
    pub fn new(rng: &mut dyn Rand) -> Self {
        Self { margin: 0, max_y: 0, max_x: 0, color: Color::new(rng), hold_color: true, mode: 0, blend: 0.0 }
    }

    /// `CTLineRender::SetupColorTransition` (0x4b0dc2e9).
    pub fn setup_color_transition(&mut self, from: u32, to: u32, count: i32, rng: &mut dyn Rand) {
        self.hold_color = false;
        self.color.setup(from, to, 1, count, rng);
    }

    /// `CTLineRender::SetupRenderMode` (0x4b0dc30e).
    pub fn setup_render_mode(&mut self, mode: i32, surface: &Surface) {
        self.mode = mode;
        match mode {
            0 => self.margin = 0,
            1 => self.margin = 1,
            2 => self.margin = 9,
            _ => {}
        }
        self.max_x = surface.width() as i32 - self.margin;
        self.max_y = surface.height() as i32 - self.margin;
    }

    /// `CTLineRender::OnBlurPoint` (0x4b0dc372): average of the pixel and its four
    /// neighbours, per channel; the top byte becomes 0.
    fn blur_point(px: &mut [u32], i: usize, w: usize) {
        let mut out = 0;
        for shift in [16, 8, 0] {
            let c = |v: u32| (v >> shift) & 0xff;
            let sum = c(px[i + w]) + c(px[i - w]) + c(px[i + 1]) + c(px[i - 1]) + c(px[i]);
            out |= (sum / 5) << shift;
        }
        px[i] = out;
    }

    /// `CTLineRender::OnRenderPoint` (0x4b0dc678).
    fn render_point(&mut self, surface: &mut Surface, i: usize, x: i32, y: i32, rng: &mut dyn Rand) {
        let (w, h) = (surface.width(), surface.height());
        if x < 2 || y < 2 || x >= w as i32 - 2 || y >= h as i32 - 2 {
            return;
        }
        let px = surface.pixels_mut();
        let c = self.color.current;
        match self.mode {
            0 => px[i] = interpolate_rgb(c, px[i], 0.9),
            1..=3 => {
                let t = if self.mode == 1 { 0.3 } else { self.blend };
                px[i] = c;
                for j in [i + 1, i - 1, i + w, i - w] {
                    px[j] = interpolate_rgb(c, px[j], t);
                }
                if self.mode != 1 {
                    for j in [i - w - 1, i - w, i - w + 1, i - 1, i, i + 1, i + w - 1, i + w, i + w + 1] {
                        Self::blur_point(px, j, w);
                    }
                }
            }
            _ => {}
        }
        if !self.hold_color {
            self.color.advance(rng);
        }
    }

    /// `CTLineRender::DrawLine` (0x4b0dc8f0): Bresenham from `(x0, y0)`, without
    /// the end point. Sets the colour transition to span the line.
    pub fn draw_line(&mut self, surface: &mut Surface, x0: i32, y0: i32, x1: i32, y1: i32, rng: &mut dyn Rand) {
        let w = surface.width() as isize;
        let mut i = w * y0 as isize + x0 as isize;
        let (mut x, mut y) = (x0, y0);
        let (mut dx, mut dy) = (x1 - x0, y1 - y0);
        let (mut sx, mut sy, mut stride) = (1, 1, w);
        if dx < 0 {
            dx = -dx;
            sx = -1;
        }
        if dy < 0 {
            dy = -dy;
            stride = -w;
            sy = -1;
        }
        let mut err = 0;
        if dx > dy {
            self.color.length = dx / self.color.count;
            for _ in 0..dx {
                self.render_point(surface, i as usize, x, y, rng);
                err += dy;
                if err > dx {
                    i += stride + sx as isize;
                    y += sy;
                    err -= dx;
                } else {
                    i += sx as isize;
                }
                x += sx;
            }
        } else {
            self.color.length = dy / self.color.count;
            for _ in 0..dy {
                self.render_point(surface, i as usize, x, y, rng);
                err += dx;
                if err > dy {
                    err -= dy;
                    i += stride + sx as isize;
                    x += sx;
                } else {
                    i += stride;
                }
                y += sy;
            }
        }
    }

    fn inside(&self, x: i32, y: i32) -> bool {
        x >= self.margin && x < self.max_x && y >= self.margin && y < self.max_y
    }

    /// `CTLineRender::DrawClippedLine` (0x4b0dcae0). Clips through a `float`
    /// slope and intercept; a vertical line gets slope 1.
    pub fn draw_clipped_line(
        &mut self,
        surface: &mut Surface,
        mut x0: i32,
        mut y0: i32,
        mut x1: i32,
        mut y1: i32,
        rng: &mut dyn Rand,
    ) {
        if !(self.inside(x0, y0) && self.inside(x1, y1)) {
            let m = self.margin;
            if (x0 < m && x1 < m)
                || (x0 >= self.max_x && x1 >= self.max_x)
                || (y0 < m && y1 < m)
                || (y0 >= self.max_y && y1 >= self.max_y)
            {
                return;
            }
            let k: f32 = if x1 == x0 { 1.0 } else { ((y1 - y0) as f64 / (x1 - x0) as f64) as f32 };
            let b = (y0 as f64 - x0 as f64 * k as f64) as f32;
            let y_at = |x: i32| round_float((x as f64 * k as f64 + b as f64) as f32);
            let x_at = |y: i32| round_float(((y as f64 - b as f64) / k as f64) as f32);
            let clip = |v: i32, max: i32| {
                if v < m {
                    Some(m)
                } else if v >= max {
                    Some(max - 1)
                } else {
                    None
                }
            };
            if let Some(x) = clip(x0, self.max_x) {
                x0 = x;
                y0 = y_at(x);
            }
            if let Some(y) = clip(y0, self.max_y) {
                y0 = y;
                x0 = x_at(y);
            }
            if let Some(x) = clip(x1, self.max_x) {
                x1 = x;
                y1 = y_at(x);
            }
            if let Some(y) = clip(y1, self.max_y) {
                y1 = y;
                x1 = x_at(y);
            }
            if !(self.inside(x0, y0) && self.inside(x1, y1)) {
                return;
            }
        }
        self.draw_line(surface, x0, y0, x1, y1, rng);
    }
}

/// `CTWaveformRender`: a waveform drawn along a line, as segments whose colour
/// steps through a ping-pong transition.
#[derive(Clone, Debug)]
pub struct WaveformRender {
    /// `+0x04`
    pub line: LineRender,
    /// `+0x44`
    pub scale: LevelScale,
    /// `+0x60`: most points per waveform.
    pub max_points: i32,
    /// `+0x64`
    pub color: Color,
    /// `+0x88`: all segments in `color.current` (cleared by `setup_color_transition`).
    pub fixed_color: bool,
    /// `+0x89`: fade the colour along each segment. Never set.
    pub smooth_color: bool,
    /// `+0x8a`: also draw the waveform mirrored across the line.
    pub mirror: bool,
}

impl WaveformRender {
    /// `CTWaveformRender::CTWaveformRender` (0x4b0dc8a6): 12 `rand()`s.
    pub fn new(rng: &mut dyn Rand) -> Self {
        let line = LineRender::new(rng);
        Self {
            line,
            scale: LevelScale::default(),
            max_points: 1,
            color: Color::new(rng),
            fixed_color: true,
            smooth_color: false,
            mirror: false,
        }
    }

    /// `CTWaveformRender::SetupColorTransition` (0x4b0dc448).
    pub fn setup_color_transition(&mut self, from: u32, to: u32, count: i32, rng: &mut dyn Rand) {
        self.fixed_color = false;
        self.color.setup(from, to, 1, count, rng);
    }

    /// `CTWaveformRender::SetupLevelsMode` (0x4b0dc483).
    pub fn setup_levels_mode(&mut self, points: i32, amplitude: i32, window: i32, frequency: i32) {
        self.max_points = points;
        self.scale.setup(points, amplitude, window, frequency);
    }

    /// `CTWaveformRender::OnStartWaveformLine` (0x4b0dc4a9, vtable +0): picks the
    /// colour of the next segment.
    fn on_start_line(&mut self, rng: &mut dyn Rand) {
        if self.fixed_color {
            self.line.hold_color = true;
            self.line.color.current = self.color.current;
            return;
        }
        let previous = self.color.current;
        self.color.advance(rng);
        if self.smooth_color {
            self.line.setup_color_transition(previous, self.color.current, 1, rng);
        } else {
            self.line.hold_color = true;
            self.line.color.current = previous;
        }
    }

    /// `CTWaveformRender::RenderWaveform` (0x4b0dcca0): the waveform along the
    /// line from `(x1, y1)` to `(x2, y2)`, offset perpendicular to it. Enhanced, the
    /// same points unrounded, the line's points placed by `place`, as one stroke.
    #[allow(clippy::too_many_arguments)]
    pub fn render_waveform(
        &mut self,
        target: &mut Target,
        place: Place,
        levels: &TimedLevel,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        rng: &mut dyn Rand,
    ) {
        let (dx, dy) = (x2 - x1, y2 - y1);
        let longest = dx.abs().max(dy.abs());
        let n = if self.max_points < longest + 1 { self.max_points } else { longest + 1 };
        self.scale.points = n;
        // The perpendicular direction, stored as floats.
        let a = fpatan(dy as f64, dx as f64).fadd(HALF_PI_F32);
        let cos_a = fcos(a).to_f32() as f64;
        let sin_a = fsin(a).to_f32() as f64;

        let l = self.scale.get_level(levels, 0);
        let ox = (cos_a * l) as f32 as f64;
        let (x1f, y1f) = (x1 as f32 as f64, y1 as f32 as f64);
        let mut px = round_f64(x1f + ox);
        let oy = l * sin_a;
        let mut py = round_f64(y1f + oy);
        let (mut mx, mut my) = (0, 0);
        if self.mirror {
            mx = round_f64(-ox + x1f);
            my = round_f64(-oy + y1f);
        }
        self.color.length = n / self.color.count;
        self.on_start_line(rng);

        // Enhanced: the unrounded points, at pixel centres, placed.
        let at = |h: &super::hi::AlchemyHi, bx: f64, by: f64, ox: f64, oy: f64| {
            let (x, y) = h.place(place, bx + 0.5, by + 0.5);
            (x + ox, y + oy)
        };
        let (mut hp, mut hm) = ((0.0, 0.0), (0.0, 0.0));
        if let Target::Hi(h) = target {
            hp = at(h, x1f, y1f, ox, oy);
            hm = at(h, x1f, y1f, -ox, -oy);
        }
        let (nf, dxf, dyf) = (n as f32 as f64, dx as f32 as f64, dy as f32 as f64);
        for i in 1..n {
            let t = (i as f64 / nf) as f32 as f64;
            let l = self.scale.get_level(levels, i);
            let bx = (dxf * t + x1f) as f32 as f64;
            let by = (dyf * t + y1f) as f32 as f64;
            let ox = cos_a * l;
            let x = round_f64(ox + bx);
            let oy = l * sin_a;
            let y = round_f64(oy + by);
            let c = self.line.color.current;
            match target {
                Target::Px(surface) => self.line.draw_clipped_line(surface, px, py, x, y, rng),
                Target::Hi(h) => {
                    let q = at(h, bx, by, ox, oy);
                    h.segment(hp.0, hp.1, q.0, q.1, c);
                    hp = q;
                }
            }
            (px, py) = (x, y);
            if self.mirror {
                // The mirrored point uses the offsets as stored to floats.
                let (ox, oy) = (ox as f32 as f64, oy as f32 as f64);
                let x = round_f64(-ox + bx);
                let y = round_f64(-oy + by);
                match target {
                    Target::Px(surface) => self.line.draw_clipped_line(surface, mx, my, x, y, rng),
                    Target::Hi(h) => {
                        let q = at(h, bx, by, -ox, -oy);
                        h.segment(hm.0, hm.1, q.0, q.1, c);
                        hm = q;
                    }
                }
                (mx, my) = (x, y);
            }
            self.on_start_line(rng);
        }
        if let Target::Hi(h) = target {
            h.stroke(self.line.mode, self.line.blend, self.line.margin);
        }
    }

    /// `CTWaveformRender::RenderWaveformRad` (0x4b0dcf57): a waveform of length
    /// `length` through `(cx, cy)` at angle `angle`. Enhanced, drawn `stretch` times
    /// as long (the same points, spaced out).
    #[allow(clippy::too_many_arguments)]
    pub fn render_waveform_rad(
        &mut self,
        target: &mut Target,
        stretch: f64,
        levels: &TimedLevel,
        cx: i32,
        cy: i32,
        angle: f32,
        length: f32,
        rng: &mut dyn Rand,
    ) {
        let half = (length as f64 * 0.5) as f32 as f64;
        let a = angle as f64;
        let x1 = round_float(fcos(a).fmul(half) as f32) + cx;
        let y1 = round_float(fsin(a).fmul(half) as f32) + cy;
        // The register keeps angle + pi at 53 bits for the sine; the cosine
        // reloads it from its float store.
        let b = a + PI_F32;
        let y2 = round_float(fsin(b).fmul(half) as f32) + cy;
        let x2 = round_float(fcos(b as f32 as f64).fmul(half) as f32) + cx;
        let place = Place::Scaled { cx: cx as f64 + 0.5, cy: cy as f64 + 0.5, k: stretch };
        self.render_waveform(target, place, levels, x1, y1, x2, y2, rng);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolate() {
        assert_eq!(interpolate_rgb(0x000000, 0xffffff, 0.0), 0x000000);
        assert_eq!(interpolate_rgb(0x000000, 0xffffff, 1.0), 0xffffff);
        assert_eq!(interpolate_rgb(0x102030, 0x302010, 0.5), 0x202020);
        // RoundFloat rounds half away from zero: -0.5 → -1.
        assert_eq!(interpolate_rgb(0x000001, 0x000000, 0.5), 0x000000);
        assert_eq!(interpolate_rgb(0xff000000, 0, 0.5), 0); // top byte dropped
    }
}

#[cfg(test)]
mod profile {
    use super::*;
    use crate::MsvcRand;

    /// Cross-sections of a line in each mode on black, colour 0x0000ff (blue = 255).
    #[test]
    #[ignore]
    fn line_profiles() {
        let mut rng = MsvcRand::with_seed(1);
        for (mode, blend) in [(0, 0.0f32), (1, 0.0), (2, 0.1), (3, 0.5)] {
            for (dx, dy) in [(100, 0), (100, 50), (100, 100)] {
                let mut s = Surface::new(200, 200);
                let mut l = LineRender::new(&mut rng);
                l.setup_render_mode(mode, &s);
                l.blend = blend;
                l.color.current = 0xff;
                l.hold_color = true;
                l.draw_line(&mut s, 50, 50, 50 + dx, 50 + dy, &mut rng);
                // Sum across the line per unit length, and the profile by perpendicular distance.
                let len = ((dx * dx + dy * dy) as f64).sqrt();
                let (nx, ny) = (-dy as f64 / len, dx as f64 / len);
                let mut bins = [0.0f64; 9];
                let mut cnt = [0.0f64; 9];
                for y in 0..200 {
                    for x in 0..200 {
                        let (px, py) = ((x - 50) as f64, (y - 50) as f64);
                        let along = (px * dx as f64 + py * dy as f64) / len;
                        if along < 20.0 || along > len - 20.0 {
                            continue;
                        }
                        let d = px * nx + py * ny;
                        let b = (d + 4.5).floor();
                        if (0.0..9.0).contains(&b) {
                            bins[b as usize] += (s.pixels()[y as usize * 200 + x as usize] & 0xff) as f64 / 255.0;
                            cnt[b as usize] += 1.0;
                        }
                    }
                }
                let prof: Vec<String> = (0..9).map(|i| format!("{:.2}", bins[i] / cnt[i].max(1.0))).collect();
                let area: f64 = (0..9).map(|i| bins[i] / cnt[i].max(1.0)).sum();
                eprintln!("mode {mode} ({dx},{dy}): {} area {area:.2}", prof.join(" "));
            }
        }
    }
}
