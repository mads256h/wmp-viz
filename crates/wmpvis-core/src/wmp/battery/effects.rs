//! The 2D effects (vtable +0x10: render(levels, engine)).

use super::engine::Engine;
use crate::TimedLevel;
use crate::x87::{fcos, fsin, ftol};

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
        let step = || ftol(self.params[0]);
        let (w, h) = (e.w, e.h);
        let wu = w as usize;
        let mut p = ((self.pos + 1) % step() + 3).max(3);
        self.pos = p;
        let a = &mut e.a;
        let at = |x: i32, y: i32| (y * w + x) as usize;
        // Top, left to right.
        while p < w - 4 {
            let i = p as usize;
            a[i - 3] = 0xf5;
            a[i - 2] = 0xff;
            a[i - 1] = 0xff;
            a[i] = 0xf5;
            a[wu + i - 2] = 0xf5;
            a[wu + i - 1] = 0xf5;
            p += step();
        }
        p -= w;
        if p < 3 {
            p += step();
        }
        // Right, top to bottom.
        while p < h - 4 {
            a[at(w - 1, p - 3)] = 0xf5;
            a[at(w - 1, p - 2)] = 0xff;
            a[at(w - 1, p - 1)] = 0xff;
            a[at(w - 1, p)] = 0xf5;
            a[at(w - 2, p - 2)] = 0xf5;
            a[at(w - 2, p - 1)] = 0xf5;
            p += step();
        }
        p -= h;
        if p < 3 {
            p += step();
        }
        // Bottom, right to left.
        while p < w - 4 {
            a[at(w - 3 - p, h - 1)] = 0xf5;
            a[at(w - 2 - p, h - 1)] = 0xff;
            a[at(w - 1 - p, h - 1)] = 0xff;
            a[at(w - p, h - 1)] = 0xf5;
            a[at(w - 2 - p, h - 2)] = 0xf5;
            a[at(w - 1 - p, h - 2)] = 0xf5;
            p += step();
        }
        p -= w;
        if p < 3 {
            p += step();
        }
        // Left, bottom to top.
        while p < h - 4 {
            a[at(0, h - p - 3)] = 0xf5;
            a[at(0, h - p - 2)] = 0xff;
            a[at(0, h - p - 1)] = 0xff;
            a[at(0, h - p)] = 0xf5;
            a[at(1, h - p - 2)] = 0xf5;
            a[at(1, h - p - 1)] = 0xf5;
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
        let base = ftol(levels.frequency[0][0] as f64 * k1 * (e.h >> 1) as f64);
        let rf = base as f32 as f64;
        let off = self.offset as f64;
        let (mut c0, mut c1) = (0u8, 0u8);
        let (mut p0, mut p1) = ((0, 0), (0, 0));
        let mut k = 0;
        while k < ftol(self.params[1]) {
            let (mut cx, mut cy) = (e.w >> 1, e.h >> 1);
            if ftol(self.params[1]) > 1 {
                let a = f32::from_bits(0x40c90fdb) as f64 / self.params[1] * k as f64 + self.angle as f64;
                let r8 = (e.w >> 3) as f64;
                cx += ftol(fcos(a).fmul(r8));
                cy += ftol(fsin(a).fmul(r8));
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
                let q0 = (ftol(cos.fmul(r0)) + cx, ftol(r0 * sin_d) + cy);
                if i != 0 {
                    e.cline(p0.0, p0.1, q0.0, q0.1, c0);
                }
                p0 = q0;
                let r1 = rf * (s1 as f64 * k1) + off;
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
        if n > 15 || ftol(p[1]) >= 0x3ff {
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
