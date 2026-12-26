//! The 2D effects (vtable +0x10: render(levels, engine)).

use super::engine::{Engine, PI_F, TAU_F};
use crate::TimedLevel;
use crate::x87::{fcos, fpatan, fsin, ftol};
use crate::{MsvcRand, Rand};

/// `CEdgeTrace` (ctor 0x4b8c8b5f, vtable 0x4b5b7d1c): dashes (0xf5 0xff 0xff 0xf5,
/// two pixels deep) every `dbl1` pixels around the border, clockwise from the top
/// left, one pixel further each frame.
pub(super) struct EdgeTrace {
    pub params: [f64; 8],
    /// +0xb0.
    pos: i32,
}

impl EdgeTrace {
    pub const FLAGS: u32 = 1;

    pub fn new() -> Self {
        let mut params = [0.0; 8];
        params[0] = 50.0;
        Self { params, pos: 0 }
    }

    /// 0x4b8c6ef6.
    pub fn render(&mut self, e: &mut Engine) {
        // Below 1 the original divides by 0 or never ends (a panel can set it).
        let step = || ftol(self.params[0]).max(1);
        let (w, h) = (e.w, e.h);
        let mut p = ((self.pos + 1) % step() + 3).max(3);
        self.pos = p;
        let hi = e.hi.is_some();
        // Pixels; enhanced, whole logical pixels. A step of 1 or 2 (a panel's) walks
        // off the edges, where the original wrote outside the surface: not drawn.
        let mut put = |x: i32, y: i32, c: u8| {
            if !(0..w).contains(&x) || !(0..h).contains(&y) {
                return;
            }
            if hi {
                e.hi_cell(x, y, c);
            } else {
                e.a[(y * w + x) as usize] = c;
            }
        };
        // Top, left to right.
        while p < w - 4 {
            put(p - 3, 0, 0xf5);
            put(p - 2, 0, 0xff);
            put(p - 1, 0, 0xff);
            put(p, 0, 0xf5);
            put(p - 2, 1, 0xf5);
            put(p - 1, 1, 0xf5);
            p += step();
        }
        p -= w;
        if p < 3 {
            p += step();
        }
        // Right, top to bottom.
        while p < h - 4 {
            put(w - 1, p - 3, 0xf5);
            put(w - 1, p - 2, 0xff);
            put(w - 1, p - 1, 0xff);
            put(w - 1, p, 0xf5);
            put(w - 2, p - 2, 0xf5);
            put(w - 2, p - 1, 0xf5);
            p += step();
        }
        p -= h;
        if p < 3 {
            p += step();
        }
        // Bottom, right to left.
        while p < w - 4 {
            put(w - 3 - p, h - 1, 0xf5);
            put(w - 2 - p, h - 1, 0xff);
            put(w - 1 - p, h - 1, 0xff);
            put(w - p, h - 1, 0xf5);
            put(w - 2 - p, h - 2, 0xf5);
            put(w - 1 - p, h - 2, 0xf5);
            p += step();
        }
        p -= w;
        if p < 3 {
            p += step();
        }
        // Left, bottom to top.
        while p < h - 4 {
            put(0, h - p - 3, 0xf5);
            put(0, h - p - 2, 0xff);
            put(0, h - p - 1, 0xff);
            put(0, h - p, 0xf5);
            put(1, h - p - 2, 0xf5);
            put(1, h - p - 1, 0xf5);
            p += step();
        }
    }
}

/// `CCircleWaveform` (ctor 0x4b8c88f9, vtable 0x4b5b7d94): both waveform channels
/// as a closed curve around a circle whose radius follows the first spectrum bin;
/// channel 1 is mirrored vertically. `dbl1` colouring mode, `dbl2` circles (more
/// than one orbit the centre), `dbl3` the share of the 1024 samples used.
pub(super) struct CircleWaveform {
    pub params: [f64; 8],
    /// +0xb0: added to every radius.
    offset: i32,
    /// +0xb4: the orbit's angle.
    angle: f32,
}

impl CircleWaveform {
    pub const FLAGS: u32 = 2;

    pub fn new() -> Self {
        let mut params = [0.0; 8];
        params[1] = 1.0;
        Self { params, offset: 20, angle: 0.0 }
    }

    /// 0x4b8c766f.
    pub fn render(&mut self, levels: &TimedLevel, e: &mut Engine) {
        let k1 = 1.0 / 256.0;
        // Scales from the scale size (enhanced: the reference size).
        let (sw, sh) = e.scale_dims();
        let base = ftol(levels.frequency[0][0] as f64 * k1 * (sh >> 1) as f64);
        let rf = base as f32 as f64;
        let off = self.offset as f64;
        let (mut c0, mut c1) = (0u8, 0u8);
        let (mut p0, mut p1) = ((0, 0), (0, 0));
        let hi = e.hi.is_some();
        let (mut f0, mut f1) = ((0.0, 0.0), (0.0, 0.0));
        let mut k = 0;
        // At most 32 circles (the original's randomizer picks 1 to 3; thousands, a
        // panel's, would take seconds a frame).
        while k < ftol(self.params[1]).min(32) {
            let (mut cx, mut cy) = (e.w >> 1, e.h >> 1);
            let (mut fx, mut fy) = (cx as f64, cy as f64);
            if ftol(self.params[1]) > 1 {
                let a = f32::from_bits(0x40c90fdb) as f64 / self.params[1] * k as f64 + self.angle as f64;
                let r8 = (sw >> 3) as f64;
                cx += ftol(fcos(a).fmul(r8));
                cy += ftol(fsin(a).fmul(r8));
                fx += a.cos() * r8;
                fy += a.sin() * r8;
            }
            if self.params[2] > 1.0 {
                self.params[2] = 1.0;
            }
            let count = ftol(self.params[2] * 1024.0);
            let countf = count as f32 as f64;
            for i in 0..count.max(0) {
                let f = i as f64 / countf;
                let theta = f * f32::from_bits(0x40490fdb) as f64; // π
                let (s0, s1) = (levels.waveform[0][i as usize], levels.waveform[1][i as usize]);
                match ftol(self.params[0]) {
                    0 => {
                        c0 = ((s0 as i32 - 128).unsigned_abs() as u8).wrapping_shl(1);
                        c1 = ((s1 as i32 - 128).unsigned_abs() as u8).wrapping_shl(1);
                    }
                    1 => {
                        c0 = s0;
                        c1 = s1;
                    }
                    2 => {
                        c0 = 0xff;
                        c1 = 0xff;
                    }
                    3 => {
                        let v = ftol(f as f32 as f64 * 768.0);
                        let b = if (v / 256) % 2 != 0 { 0xff - v as u8 } else { v as u8 };
                        c0 = b;
                        c1 = b;
                    }
                    _ => {}
                }
                let cos = fcos(theta);
                let cos_d = cos.to_f64();
                let sin_d = fsin(theta).to_f64();
                // Channel 0 multiplies by the unrounded cosine, channel 1 by the stored one.
                let r0 = rf * (s0 as f64 * k1) + off;
                let r1 = rf * (s1 as f64 * k1) + off;
                if hi {
                    // Points at full precision, the radius too (the bin unrounded).
                    let rh = levels.frequency[0][0] as f64 * k1 * (sh >> 1) as f64;
                    let (r0, r1) = (rh * (s0 as f64 * k1) + off, rh * (s1 as f64 * k1) + off);
                    let q0 = (fx + 0.5 + cos_d * r0, fy + 0.5 + sin_d * r0);
                    let q1 = (fx + 0.5 + cos_d * r1, fy + 0.5 - sin_d * r1);
                    if i != 0 {
                        e.hi_line(f0.0, f0.1, q0.0, q0.1, c0, true);
                        e.hi_line(f1.0, f1.1, q1.0, q1.1, c1, true);
                    }
                    (f0, f1) = (q0, q1);
                    continue;
                }
                let q0 = (ftol(cos.fmul(r0)) + cx, ftol(r0 * sin_d) + cy);
                if i != 0 {
                    e.cline(p0.0, p0.1, q0.0, q0.1, c0);
                }
                p0 = q0;
                let q1 = (ftol(cos_d * r1) + cx, cy - ftol(r1 * sin_d));
                if i != 0 {
                    e.cline(p1.0, p1.1, q1.0, q1.1, c1);
                }
                p1 = q1;
            }
            k += 1;
        }
        self.angle = (self.angle as f64 + f32::from_bits(0x3d490fdb) as f64) as f32; // π/64
    }
}

/// The four border lines in `c` (the edge effects' 0x4b8c2a8a calls).
fn border(e: &mut Engine, c: u8) {
    if e.hi.is_some() {
        return e.hi_border(c);
    }
    let (w, h) = (e.w, e.h);
    e.line(0, 0, w - 1, 0, c);
    e.line(w - 1, 0, w - 1, h - 1, c);
    e.line(w - 1, h - 1, 0, h - 1, c);
    e.line(0, h - 1, 0, 0, c);
}

/// `CEdgeGradiant` (ctor 0x4b8c877f, vtable 0x4b5b7d34): the border in an index
/// that walks 0..=255 and back, one step a frame.
pub(super) struct EdgeGradient {
    pub params: [f64; 8],
    /// +0xb0, +0xb4.
    value: i32,
    dir: i32,
}

impl EdgeGradient {
    pub const FLAGS: u32 = 1;

    pub fn new() -> Self {
        Self { params: [0.0; 8], value: 0, dir: 1 }
    }

    /// 0x4b8c7196: turns round only once the value is already out of range, so it
    /// reaches -1 and 256 (shown as 255 and 0).
    pub fn render(&mut self, e: &mut Engine) {
        if !(0..=255).contains(&self.value) {
            self.dir = -self.dir;
        }
        self.value += self.dir;
        border(e, self.value as u8);
    }
}

/// `CCosEdgeGradiant` (ctor 0x4b8c87e1, vtable 0x4b5b7d4c): the border in
/// `(cos φ + 1)·…`, φ advancing by `dbl1` a frame.
pub(super) struct CosEdgeGradient {
    pub params: [f64; 8],
    /// +0xb0.
    phase: f64,
}

impl CosEdgeGradient {
    pub const FLAGS: u32 = 1;

    pub fn new() -> Self {
        Self { params: [0.0; 8], phase: 0.0 }
    }

    /// 0x4b8c7271.
    pub fn render(&mut self, e: &mut Engine) {
        self.phase += self.params[0];
        if self.phase > 6.2831854820251465 {
            self.phase = 0.0;
        }
        let c = ftol(fcos(self.phase).fmul(253.0) + 1.0) as u8;
        border(e, c);
    }
}

/// `CWaveEdge` (ctor 0x4b8c8843, vtable 0x4b5b7d64): channel 0 along the top and
/// left edges, channel 1 along the bottom and right, of the waveform (`dbl1 == 0`)
/// or the spectrum.
pub(super) struct WaveEdge {
    pub params: [f64; 8],
}

impl WaveEdge {
    pub const FLAGS: u32 = 1;

    pub fn new() -> Self {
        Self { params: [0.0; 8] }
    }

    /// 0x4b8c734b.
    pub fn render(&mut self, levels: &TimedLevel, e: &mut Engine) {
        let src = if self.params[0] == 0.0 { &levels.waveform } else { &levels.frequency };
        if e.hi.is_some() {
            return e.hi_wave_edge(&src[0], &src[1]);
        }
        let (w, h) = (e.w, e.h);
        let wu = w as usize;
        for x in 0..(w - 1).max(0) as usize {
            e.a[x] = src[0][x % 1024];
            e.a[(h - 1) as usize * wu + x] = src[1][x % 1024];
        }
        for y in 0..(h - 1).max(0) as usize {
            e.a[y * wu] = src[0][y % 1024];
            e.a[y * wu + wu - 1] = src[1][y % 1024];
        }
    }
}

/// `CSpectrumEdge` (ctor 0x4b8c8891, vtable 0x4b5b7d7c): the border in the
/// spectrum's level, averaged over `dbl3` frames of `dbl2` bins. `dbl1 == 0`
/// inverts it, `dbl1 > 5` scales it by 0.9.
pub(super) struct SpectrumEdge {
    pub params: [f64; 8],
    /// +0xb0: 15 sums, then +0xec the index (read as a 16th sum when `dbl3` ≥ 15).
    hist: [i32; 16],
}

impl SpectrumEdge {
    pub const FLAGS: u32 = 1;

    pub fn new() -> Self {
        Self { params: [0.0; 8], hist: [0; 16] }
    }

    /// 0x4b8c7464.
    pub fn render(&mut self, levels: &TimedLevel, e: &mut Engine) {
        let p = self.params;
        if p[1] == 0.0 || p[2] <= 0.0 {
            return;
        }
        let n = ftol(p[2]);
        // Below 1 (a panel's) the original divides by 0.
        // (`p[1] < 1023`: `ftol` gives 0 for a panel's huge values, and the bins
        // would be read past the spectrum.)
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        if !(1..=15).contains(&n) || ftol(p[1]) >= 0x3ff || !(p[1] < 1023.0) {
            return;
        }
        let idx = ((self.hist[15] + 1) % n) as usize;
        self.hist[15] = idx as i32;
        self.hist[idx] = 0;
        // Odd pairs: bin i of channel 0 with bin i + 1 of channel 1, every other i.
        let mut i = 0usize;
        while (i as f64) < p[1] {
            self.hist[idx] += levels.frequency[1][i + 1] as i32 + levels.frequency[0][i] as i32;
            i += 2;
        }
        let mut sum = 0i32;
        let mut j = 0u8;
        if 0.0 < p[2] {
            loop {
                sum = sum.wrapping_add(self.hist[j as usize & 15]);
                j = j.wrapping_add(1);
                if (j as f64) >= p[2] {
                    break;
                }
            }
        }
        let mut c = ftol(sum as f64 / (p[2] * p[1])) as u8;
        if p[0] == 0.0 {
            c = 0xff - c;
        } else if p[0] > 5.0 {
            c = ftol(c as f64 * f32::from_bits(0x3f666666) as f64) as u8; // 0.9
        }
        border(e, c);
    }
}

/// `CJiggyScribble` (ctor 0x4b8c8af9, vtable 0x4b5b7ddc): an epicycle,
/// `dbl1·e^(i·dbl4·t) + amp·e^(i·t)`, rotated, in `dbl3` points round the centre, where
/// `amp = (dbl2 − dbl1)·(6 low bins)/1530`. Dots in 0xff, or clamped lines when
/// `dbl7 == 9`. `dbl5` turns it each frame.
pub(super) struct JiggyScribble {
    pub params: [f64; 8],
    /// +0xb8.
    rot: f64,
}

impl JiggyScribble {
    pub const FLAGS: u32 = 2;

    pub fn new() -> Self {
        Self { params: [0.0; 8], rot: 0.0 }
    }

    /// 0x4b8c8211.
    pub fn render(&mut self, levels: &TimedLevel, e: &mut Engine) {
        let p = self.params;
        let lines = p[6] == 9.0;
        let step = if p[2] != 0.0 { TAU_F / p[2] } else { 0.0 };
        let f = &levels.frequency;
        let s = [f[1][3], f[1][5], f[1][1], f[0][4], f[0][2], f[0][0]].iter().map(|&b| b as i32).sum::<i32>();
        let amp = s as f64 * 0.00065359477124183 * (p[1] - p[0]);
        let v = p[4] + self.rot;
        self.rot = if v > TAU_F { v - TAU_F } else { v };
        let (cx, cy) = ((e.w >> 1) as f64, (e.h >> 1) as f64);
        let rot = self.rot;
        let point = |t: f64| {
            let u = t * p[3];
            let a = fcos(u).fmul(p[0]) + fcos(t).fmul(amp);
            let b = fsin(u).fmul(p[0]) + fsin(t).fmul(amp);
            let r = (b * b + a * a).sqrt();
            // fpatan(st1 = a, st0 = b): the angle of (b, a), x and y swapped.
            let th = fpatan(a, b).fadd(rot);
            (fcos(th).fmul(r) + cx, fsin(th).fmul(r) + cy)
        };
        let mut prev = if lines { point(0.0) } else { (0.0, 0.0) };
        let mut t = 0.0f64;
        let mut i = 0;
        // At most 8192 points (the original's randomizer picks 300..1300; a panel's
        // million would take seconds a frame).
        while i < ftol(p[2]).min(8192) {
            let (x, y) = point(t);
            if e.hi.is_some() {
                if lines {
                    e.hi_line(prev.0, prev.1, x, y, 0xff, true);
                    prev = (x, y);
                } else {
                    e.hi_dot(x, y, 0xff);
                }
            } else if lines {
                e.cline(ftol(prev.0), ftol(prev.1), ftol(x), ftol(y), 0xff);
                prev = (x, y);
            } else if x >= 0.0 && y >= 0.0 && (e.w as f64) > x && (e.h as f64) > y {
                e.a[(ftol(y) * e.w + ftol(x)) as usize] = 0xff;
            }
            t += step;
            i += 1;
        }
    }
}

/// The bouncing point (+0xc0 in `CJDar` and `CGalaxy`; 0x4b8c792d, 0x4b8c795a,
/// 0x4b8c799f). It bounces inside a fixed 512×352 box whatever the surface size.
#[derive(Clone, Debug)]
pub(super) struct Bouncer {
    x: i32,
    y: i32,
    min: (i32, i32),
    max: (i32, i32),
    size: (i32, i32),
    vx: f32,
    vy: f32,
    fx: f32,
    fy: f32,
}

impl Bouncer {
    fn new() -> Self {
        Self { x: 0, y: 0, min: (0, 0), max: (0x200, 0x160), size: (40, 40), vx: 0.0, vy: 0.0, fx: 0.0, fy: 0.0 }
    }

    fn place(&mut self, x: i32, y: i32) {
        self.x = x;
        self.fx = x as f32;
        self.y = y;
        self.fy = y as f32;
    }

    /// 0x4b8c799f.
    fn step(&mut self, k: f32) {
        let ax = k as f64 * self.vx as f64 + self.fx as f64;
        self.fx = ax as f32;
        self.fy = (k as f64 * self.vy as f64 + self.fy as f64) as f32;
        // x from the unrounded sum, y from the stored float.
        self.x = ftol(ax);
        self.y = ftol(self.fy as f64);
        if (self.x + self.size.0 >= self.max.0 && 0.0 < self.vx) || (self.x <= self.min.0 && self.vx < 0.0) {
            self.vx = -self.vx;
        }
        if (self.y <= self.min.1 && self.vy < 0.0) || (self.y + self.size.1 >= self.max.1 && 0.0 < self.vy) {
            self.vy = -self.vy;
        }
    }
}

/// `CJDar` (ctor 0x4b8c8969, vtable 0x4b5b7dac): `ftol(dbl4)` rays from the centre,
/// each as long as its share of the spectrum, joined in turn by arcs around the
/// bouncing point (mirrored through the centre too when `dbl3 == 0`). `dbl2` picks
/// which way each arc turns (0 alternate, 1 toggle across frames, else random),
/// `dbl5` how far, `dbl6 == 0` lines instead of dots. The colour drifts with the bass.
pub(super) struct JDar {
    pub params: [f64; 8],
    /// +0xb0.
    color: u8,
    /// +0xb8.
    angle: f64,
    /// +0xc0.
    pivot: Bouncer,
    /// +0xfc.
    toggle: i32,
}

impl JDar {
    pub const FLAGS: u32 = 2;

    /// The ctor draws 7 numbers from `rand()` (before `srand`, at engine creation).
    pub fn new(rng: &mut MsvcRand) -> Self {
        let mut params = [0.0; 8];
        params[1] = 1.0;
        params[6] = 100.0;
        let k = f32::from_bits(0x38000100) as f64; // 3.051851e-05
        let color = (rng.rand() % 256) as u8;
        let angle = rng.rand() as f64 * k * PI_F;
        let y = rng.rand() % 200;
        let x = rng.rand() % 200;
        let mut pivot = Bouncer::new();
        pivot.place(x, y);
        pivot.vy = (rng.rand() as f64 * k) as f32;
        pivot.vx = (rng.rand() as f64 * k) as f32;
        Self { params, color, angle, pivot, toggle: 0 }
    }

    /// 0x4b8c7b5d.
    pub fn render(&mut self, levels: &TimedLevel, e: &mut Engine, rng: &mut MsvcRand) {
        let p = self.params;
        if p[3] == 0.0 {
            return;
        }
        let rays = ftol(p[3]);
        self.pivot.step(6.0);
        let f = &levels.frequency;
        let bass = (f[1][0] as i32 + f[0][1] as i32 + f[0][0] as i32) as f64 * f32::from_bits(0x38e90453) as f64; // 1/9000
        let n = ftol(-6.0 * bass);
        let a = bass + self.angle;
        self.color = (self.color as i32 - n).rem_euclid(256) as u8;
        self.angle = if a > TAU_F { a - TAU_F } else { a };
        let (cx, cy) = (e.w >> 1, e.h >> 1);
        let (mut px, mut py) = (cx, cy);
        // Enhanced: points at full precision (pixel centres for the centre).
        let (mut fpx, mut fpy) = (cx as f64 + 0.5, cy as f64 + 0.5);
        let len = rng.rand() % (e.scale_dims().0 >> 1);
        let mut sum = 0i32;
        for k in 0..512 {
            sum += f[1][2 * k + 1] as i32 + f[0][2 * k] as i32;
        }
        let per = if rays == 0 { 0 } else { 1024 / rays };
        if sum == 0 || per == 0 || rays <= 0 {
            return;
        }
        // The spectrum as WMP lays it out: channel 0's 1024 bins, then channel 1's.
        let bin = |i: usize| if i < 1024 { f[0][i] } else { f[1][i - 1024] } as f64;
        let (lenf, sumf) = (len as f64, sum as f64);
        let inv = 1.0 / (per as f64 * 255.0);
        let lines = p[5] == 0.0;
        let mut acc = 0i32;
        let mut base = 0x7ffusize;
        for i in 0..rays {
            // Pairs walking down from base - 0x3ff and base: an odd mix of bins.
            let mut part = 0.0f64;
            if per > 1 {
                let mut q = base;
                for _ in 0..((per - 2) >> 1) + 1 {
                    part = part + bin(q - 0x3ff) + bin(q);
                    q -= 2;
                }
            }
            acc += ftol(part);
            let radius = acc as f64 * lenf / sumf;
            let mut off = inv * part * p[4];
            let flip = match ftol(p[1]) {
                0 => i % 2 == 0,
                1 => {
                    self.toggle = (self.toggle + 1) % 2;
                    self.toggle == 0
                }
                _ => rng.rand() % 2 == 1,
            };
            if flip {
                off *= -1.0;
            }
            let th = off + self.angle;
            if e.hi.is_some() {
                let (x, y) = (th.cos() * radius + cx as f64 + 0.5, th.sin() * radius + cy as f64 + 0.5);
                let (bx, by) = (self.pivot.fx as f64 + 0.5, self.pivot.fy as f64 + 0.5);
                e.hi_arc((fpx, fpy), (x, y), (bx, by), 100, self.color, 0xff, lines, 3);
                if p[2] == 0.0 {
                    let (w, h) = (e.w as f64, e.h as f64);
                    e.hi_arc((w - fpx, h - fpy), (w - x, h - y), (w - bx, h - by), 100, self.color, 0xff, lines, 3);
                }
                (fpx, fpy) = (x, y);
                base -= per as usize;
                continue;
            }
            let x = ftol(fcos(th).fmul(radius)) + cx;
            let y = ftol(fsin(th).fmul(radius)) + cy;
            let (bx, by) = (self.pivot.x, self.pivot.y);
            e.arc(px, py, x, y, bx, by, 100, self.color, 0xff, lines, 3);
            if p[2] == 0.0 {
                let (w, h) = (e.w, e.h);
                e.arc(w - px, h - py, w - x, h - y, w - bx, h - by, 100, self.color, 0xff, lines, 3);
            }
            px = x;
            py = y;
            base -= per as usize;
        }
    }
}

/// The `1/32767` (f32 3.051851e-05) the randomizers scale `rand()` by.
const RK: f64 = 3.0518509447574615e-05;

impl JDar {
    /// 0x4b8c7a48.
    pub fn randomize(&mut self, rng: &mut MsvcRand) {
        let p = &mut self.params;
        p[0] = (rng.rand() % 100 + 5) as f64;
        p[1] = (rng.rand() % 4) as f64;
        p[2] = (rng.rand() % 2) as f64;
        // pow(2.0, n): exact.
        p[3] = (1 << (rng.rand() % 4 + 2)) as f64;
        p[4] = rng.rand() as f64 * RK * 1.5f32 as f64 + 0.3f32 as f64;
        p[5] = (rng.rand() % 2) as f64;
        p[6] = (rng.rand() % 95 + 5) as f64;
        self.color = (rng.rand() % 256) as u8;
        let y = rng.rand() % 200;
        let x = rng.rand() % 200;
        self.pivot.place(x, y);
        self.pivot.vy = (rng.rand() as f64 * RK) as f32;
        self.pivot.vx = (rng.rand() as f64 * RK) as f32;
    }
}

/// `CGalaxy` (ctor 0x4b8c8a4d, vtable 0x4b5b7dc4; Randomization only): `dbl1` pairs
/// of spiral arms, arcs from the centre (offset by a bouncing point) out to the bass
/// times (h + `dbl6`), curving through a point turned by the waveform. The whole turns
/// with the bass (`dbl3`). With `dbl6 < 2` the bouncing point is pulled back to the
/// centre (`dbl7`), damped (`dbl8`) and pushed sideways by the bass, inside ±(w, h).
pub(super) struct Galaxy {
    pub params: [f64; 8],
    /// +0xb0.
    rot: f64,
    /// +0xb8.
    pivot: Bouncer,
}

/// 1/1530 (0x4b78bd28): six bins' sum to 0..1.
const SIX_BINS: f64 = 0.00065359477124183;
/// 1/255 (0x4b78bd30).
const INV_255: f64 = 0.00392156862745098;

impl Galaxy {
    pub const FLAGS: u32 = 2;

    /// Two numbers from `rand()` (before `srand`, after `CJDar`'s).
    pub fn new(rng: &mut MsvcRand) -> Self {
        let mut pivot = Bouncer::new();
        pivot.place(0, 0);
        pivot.vy = (rng.rand() as f64 * RK * 5.6f32 as f64) as f32;
        pivot.vx = (rng.rand() as f64 * RK * 5.6f32 as f64) as f32;
        Self { params: [0.0; 8], rot: 0.0, pivot }
    }

    /// 0x4b8c7ea9.
    pub fn randomize(&mut self, rng: &mut MsvcRand) {
        let rk = |rng: &mut MsvcRand| rng.rand() as f64 * RK;
        let p = &mut self.params;
        p[0] = (rng.rand() % 5 + 1) as f64;
        match rng.rand() % 4 {
            0 => p[1] = (rng.rand() % 100 + 9) as f64,
            _ => p[1] = (rng.rand() % 20 + 10) as f64,
        }
        p[2] = if p[0] == 0.0 { 0.10000000149011612 } else { (rk(rng) * 0.4f32 as f64 + 0.05f32 as f64) / p[0] };
        p[3] = (rng.rand() % 56 + 200) as f64;
        p[4] = (rng.rand() % 10) as f64;
        p[5] = (rng.rand() % 150) as f64;
        p[6] = rk(rng) * f32::from_bits(0x35210fb0) as f64; // 6e-7
        p[7] = rk(rng) * 0.3f32 as f64;
        if p[5] < 3.0 {
            let y = rng.rand() % 200;
            let x = rng.rand() % 200;
            self.pivot.place(x, y);
        } else {
            self.pivot.place(0, 0);
        }
        self.pivot.vy = (rk(rng) * 5.6f32 as f64) as f32;
        self.pivot.vx = (rk(rng) * 5.6f32 as f64) as f32;
    }

    /// 0x4b8c84a5.
    pub fn render(&mut self, levels: &TimedLevel, e: &mut Engine) {
        let p = self.params;
        let f = &levels.frequency;
        let six = |i: usize| {
            (f[0][i] as i32 + f[0][i + 2] as i32 + f[0][i + 4] as i32)
                + (f[1][i + 1] as i32 + f[1][i + 3] as i32 + f[1][i + 5] as i32)
        };
        if p[5] < 2.0 {
            let b = &mut self.pivot;
            let (fx, fy, vx, vy) = (b.fx as f64, b.fy as f64, b.vx as f64, b.vy as f64);
            let r2 = fx * fx + fy * fy;
            let ax = -fx * r2 * p[6] - vx * p[7];
            let ay = -fy * r2 * p[6] - vy * p[7];
            let s = six(0) as f64 * SIX_BINS;
            let len = (vy * vy + vx * vx).sqrt();
            let (ux, uy) = if len == 0.0 { (0.0, 0.0) } else { (vy / len, -vx / len) };
            let dy = (uy * s + ay) as f32;
            let dx = (ux * s + ax) as f32;
            let (sw, sh) = e.scale_dims();
            b.min = (-sw, -sh);
            b.max = (sw, sh);
            // 0x4b8c797f.
            b.vx = (dx as f64 + b.vx as f64) as f32;
            b.vy = (dy as f64 + b.vy as f64) as f32;
            b.step(0.6);
        }
        let rot = six(0) as f64 * SIX_BINS * p[2] + self.rot;
        self.rot = if rot > TAU_F { rot - TAU_F } else { rot };
        let n = ftol(p[0]);
        let step = if n > 0 { PI_F / n as f64 } else { 0.5 };
        let reach = e.scale_dims().1 as f64 + p[5];
        for i in 0..n.clamp(0, 50) as usize {
            let r = six(i) as f64 * SIX_BINS * reach;
            let wl = levels.waveform[0][i] as f64 * INV_255;
            let rw = levels.waveform[1][i] as f64 * INV_255 * r;
            self.arm(e, i as f64 * step + self.rot, r, rw, wl);
        }
    }

    /// 0x4b8c802d: an arm and its mirror through the centre: an arc from the centre
    /// to `r` at `angle`, round the point `rw` along the arm, turned by `1 − wl`.
    fn arm(&self, e: &mut Engine, angle: f64, r: f64, rw: f64, wl: f64) {
        let p = &self.params;
        let cx = (e.w >> 1) + self.pivot.x;
        let cy = (e.h >> 1) + self.pivot.y;
        let c = fcos(angle);
        let x1 = ftol(c.fmul(r));
        let s = fsin(angle);
        let y1 = ftol(s.fmul(r));
        let q = 1.0 - wl;
        let x2 = ftol(y1 as f64 * q) + ftol(c.fmul(rw));
        let y2 = ftol(s.to_f64() * rw) - ftol(x1 as f64 * q);
        let n = ftol(p[3]);
        let lines = p[4] == 0.0;
        if e.hi.is_some() {
            let (c, s) = (angle.cos(), angle.sin());
            let (x1, y1) = (c * r, s * r);
            let (x2, y2) = (y1 * q + c * rw, s * rw - x1 * q);
            let cx = (e.w >> 1) as f64 + self.pivot.fx as f64 + 0.5;
            let cy = (e.h >> 1) as f64 + self.pivot.fy as f64 + 0.5;
            e.hi_arc((cx, cy), (cx + x1, cy + y1), (cx + x2, cy + y2), n, 0xff, n as u8, lines, 0);
            e.hi_arc((cx, cy), (cx - x1, cy - y1), (cx - x2, cy - y2), n, 0xff, n as u8, lines, 0);
            return;
        }
        e.arc(cx, cy, cx + x1, cy + y1, cx + x2, cy + y2, n, 0xff, n as u8, lines, 0);
        e.arc(cx, cy, cx - x1, cy - y1, cx - x2, cy - y2, n, 0xff, n as u8, lines, 0);
    }
}
