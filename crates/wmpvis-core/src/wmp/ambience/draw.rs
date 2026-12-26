//! Ambience's pixel operations on its 8-bit surfaces, and the warp maps.
//!
//! Surfaces are bottom-up DIB sections: row 0 is the bottom of the picture. All
//! coordinates here are memory coordinates, like the original's. The pitch equals
//! the width at every resolution Ambience offers (all multiples of 4).

use crate::x87::{Ext, fcos, fpatan, fsin, ftol};

/// `float(3.14159)`, the original's pi.
#[allow(clippy::approx_constant)]
pub const PI_F: f32 = 3.14159;
/// `1/256` (0x4b723814).
pub const INV256: f64 = 0.00390625;
/// `float(1/255)` (0x4b6b3484).
pub const INV255_F: f32 = 1.0 / 255.0;

/// An 8-bit surface (`CDIBSurface`), `w * h` palette indices.
#[derive(Clone)]
pub struct Surf {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u8>,
}

impl Surf {
    /// A fresh DIB section is zero-filled.
    pub fn new(w: i32, h: i32) -> Self {
        Self { w, h, px: vec![0; (w * h) as usize] }
    }

    /// A store through an unchecked pointer into the bits. Off-surface stores land
    /// in neighbouring rows, as in the original; ones outside the buffer are lost.
    #[inline]
    pub fn put_at(&mut self, offset: i32, c: u8) {
        if let Some(p) = usize::try_from(offset).ok().and_then(|o| self.px.get_mut(o)) {
            *p = c;
        }
    }

    #[inline]
    pub fn put(&mut self, x: i32, y: i32, c: u8) {
        self.put_at(y * self.w + x, c);
    }

    /// 0x4b721295: fills every row with `c`.
    pub fn fill(&mut self, c: u8) {
        self.px.fill(c);
    }

    /// 0x4b720e69: a Bresenham line without clipping, both ends included.
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u8) {
        let pitch = self.w;
        let mut p = pitch * y0 + x0;
        let (mut dy, mut ystep) = (y1 - y0, pitch);
        if dy < 0 {
            dy = -dy;
            ystep = -pitch;
        }
        let (mut dx, mut xstep) = (x1 - x0, 1);
        if dx < 0 {
            dx = -dx;
            xstep = -1;
        }
        let mut err = 0;
        if dx <= dy {
            for _ in 0..dy + 1 {
                self.put_at(p, c);
                err += dx;
                p += ystep;
                if err > dy {
                    err -= dy;
                    p += xstep;
                }
            }
        } else {
            for _ in 0..dx + 1 {
                self.put_at(p, c);
                p += xstep;
                err += dy;
                if err > dx {
                    err -= dx;
                    p += ystep;
                }
            }
        }
    }

    /// 0x4b722f65: `line` with every coordinate clamped onto the surface.
    pub fn cline(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u8) {
        let (w, h) = (self.w, self.h);
        self.line(x0.clamp(0, w - 1), y0.clamp(0, h - 1), x1.clamp(0, w - 1), y1.clamp(0, h - 1), c);
    }

    /// The four edges, as several presets draw them.
    pub fn frame(&mut self, c: u8) {
        let (w, h) = (self.w, self.h);
        self.line(0, 0, w - 1, 0, c);
        self.line(0, h - 1, w - 1, h - 1, c);
        self.line(0, 0, 0, h - 1, c);
        self.line(w - 1, 0, w - 1, h - 1, c);
    }

    /// 0x4b7232f5: maps the edge pixels through `lut`.
    pub fn border_lut(&mut self, lut: &[u8; 256]) {
        let (w, h) = (self.w as usize, self.h as usize);
        for x in 0..w {
            self.px[x] = lut[self.px[x] as usize];
        }
        for y in 1..h.saturating_sub(1) {
            for x in [y * w, y * w + w - 1] {
                self.px[x] = lut[self.px[x] as usize];
            }
        }
        for x in (h - 1) * w..h * w {
            self.px[x] = lut[self.px[x] as usize];
        }
    }
}

/// 0x4b720df9: `dst = ring[sum of the 5-point cross]` inside the border; the
/// border of `dst` keeps what it had.
pub fn blur(src: &Surf, dst: &mut Surf, ring: &[u8; 0x500]) {
    let w = src.w as usize;
    for y in 1..src.h as usize - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            let s = src.px[i + w] as usize
                + src.px[i - w] as usize
                + src.px[i - 1] as usize
                + src.px[i + 1] as usize
                + src.px[i] as usize;
            dst.px[i] = ring[s];
        }
    }
}

/// 0x4b7231bf: `dst[i] = src[map[i]]`.
pub fn warp(src: &Surf, dst: &mut Surf, map: &[i32]) {
    for (d, &m) in dst.px.iter_mut().zip(map) {
        *d = src.px[m as usize];
    }
}

/// The geometry the map builders read: `+0xc6c..+0xc78` and the pitch.
#[derive(Clone, Copy)]
pub struct Geom {
    pub w: i32,
    pub h: i32,
    pub cx: i32,
    pub cy: i32,
    /// The size the builders take their scales from (radii, lens size): the
    /// surface's, except in enhanced mode (the reference size).
    pub sw: i32,
    pub sh: i32,
}

impl Geom {
    pub fn new(w: i32, h: i32) -> Self {
        Self { w, h, cx: w / 2, cy: h / 2, sw: w, sh: h }
    }

    /// Shared skeleton of the polar map builders: `f(dxp, dyp)` gives the angle and
    /// radius to sample from, or `None` for the identity.
    fn polar(&self, f: impl Fn(i32, i32) -> Option<(f64, f64)> + Sync) -> Vec<i32> {
        let (w, h) = (self.w, self.h);
        let mut map = vec![0; (w * h) as usize];
        // The original walks column by column; every entry is its own, so rows on
        // threads give the same map.
        crate::wmp::hires::par_bands_of(&mut map, w as usize, 2, |y0, band| {
            for (k, row) in band.chunks_mut(w as usize).enumerate() {
                let y = (y0 + k) as i32;
                for x in 0..w {
                    let identity = y * w + x;
                    let v = f(self.cx - x, self.cy - y)
                        .map(|(theta, r)| {
                            let iy = ftol(fsin(theta).fmul(r));
                            let ix = ftol(fcos(theta).fmul(r));
                            (w - ix - self.cx, h - iy - self.cy)
                        })
                        .filter(|&(nx, ny)| (0..w).contains(&nx) && (0..h).contains(&ny))
                        .map_or(identity, |(nx, ny)| ny * w + nx);
                    row[x as usize] = v;
                }
            }
        });
        map
    }

    fn dist(dxp: i32, dyp: i32) -> f64 {
        ((dyp * dyp + dxp * dxp) as f64).sqrt()
    }

    fn angle(dxp: i32, dyp: i32) -> Ext {
        fpatan(dyp as f64, dxp as f64)
    }

    /// `sqrt(w² + h²) / 2`, the radius M2 and M3 scale by.
    fn half_diag(&self) -> f64 {
        ((self.sw * self.sw + self.sh * self.sh) as f64).sqrt() * 0.5
    }

    /// 0x4b8b914b: rotate by `a`, pull in by `b`.
    pub fn m1(&self, a: f32, b: f32) -> Vec<i32> {
        self.polar(|dxp, dyp| {
            let theta = Self::angle(dxp, dyp).fadd(a as f64);
            let r = Self::dist(dxp, dyp) - b as f64;
            (r > 0.0).then_some((theta, r))
        })
    }

    /// `b * ((R - d) / R)` for negative `b`, else `b * (d / R)`.
    fn pull(b: f32, big_r: f64, inv_r: f64, d: f64) -> f64 {
        let k = if b < 0.0 { (big_r - d) * inv_r } else { inv_r * d };
        k * b as f64
    }

    /// 0x4b8b92a4: rotate by `a`, pull by `b` scaled with the distance.
    pub fn m2(&self, a: f32, b: f32) -> Vec<i32> {
        let big_r = self.half_diag();
        let inv_r = 1.0 / big_r;
        self.polar(|dxp, dyp| {
            let d = Self::dist(dxp, dyp);
            let theta = Self::angle(dxp, dyp).fadd(a as f64);
            let r = d - Self::pull(b, big_r, inv_r, d);
            (r > 0.0).then_some((theta, r))
        })
    }

    /// 0x4b8b9450: like M2, but the rotation grows with |x| and flips sign by
    /// quadrant; no check that the radius stays positive.
    pub fn m3(&self, a: f32, b: f32) -> Vec<i32> {
        let big_r = self.half_diag();
        let inv_r = 1.0 / big_r;
        let cx = self.sw / 2;
        self.polar(|dxp, dyp| {
            let theta0 = Self::angle(dxp, dyp).to_f64();
            let d = Self::dist(dxp, dyp);
            let mut q = dxp as f64 / cx as f64;
            if q < 0.0 {
                q = -q;
            }
            q *= a as f64;
            if (dxp < 0) != (dyp < 0) {
                q = -q;
            }
            let theta = q + theta0;
            let r = d - Self::pull(b, big_r, inv_r, d);
            Some((theta, r))
        })
    }

    /// 0x4b6397d5: ripples of width `b`: within each band the radius is pulled in
    /// by a cubic.
    pub fn m4(&self, a: f32, b: f32) -> Vec<i32> {
        let b = b as f64;
        let ib = 1.0 / b;
        self.polar(|dxp, dyp| {
            let d = Self::dist(dxp, dyp);
            let theta = Self::angle(dxp, dyp).fadd(a as f64);
            let (mut dd, mut m, mut n) = (d, 0.0, 200);
            while dd > b {
                n -= 1;
                dd -= b;
                m += b;
                if n < 0 {
                    break;
                }
            }
            let t = (b - dd) * ib;
            let mut r = d - t * t * t * b;
            if r <= m {
                r = m;
            }
            Some((theta, r))
        })
    }

    /// 0x4b8b9601: a lens of radius `cy - 10`.
    pub fn m5(&self, a: f32) -> Vec<i32> {
        assert!(self.cy > 10, "M5 leaves its map unwritten for cy <= 10");
        let k = (self.sh / 2 - 10) as f64;
        self.polar(|dxp, dyp| {
            let d = Self::dist(dxp, dyp);
            let theta = Self::angle(dxp, dyp).fadd(a as f64);
            if d > k {
                return None;
            }
            let t = d / k;
            let mut u = t * t * t * k;
            if u < 1.0 {
                u = 1.0;
            }
            let mut r = d - u;
            if r <= 0.0 {
                r = 0.0;
            }
            Some((theta, r))
        })
    }

    /// 0x4b8b97a9: twist growing towards the vertical centre line.
    pub fn m6(&self, a: f32) -> Vec<i32> {
        let cx = self.sw / 2;
        self.polar(|dxp, dyp| {
            let theta0 = Self::angle(dxp, dyp).to_f64();
            let d = Self::dist(dxp, dyp);
            let mut t = 1.0 - dxp.abs() as f64 / cx as f64;
            if t < 0.05 {
                t = 0.05f32 as f64;
            }
            let theta = a as f64 * t + theta0;
            let mut v = (1.0 - t) * d;
            for _ in 0..5 {
                v *= t;
            }
            Some((theta, d + v))
        })
    }

    /// 0x4b8b9925: Niagara's falls, a clamped offset map (not polar).
    pub fn m7(&self, pb: i32, pa: i32) -> Vec<i32> {
        let (w, h, cx) = (self.w, self.h, self.cx);
        let mut map = vec![0; (w * h) as usize];
        let (pbf, paf) = (pb as f64, pa as f64);
        for x in 0..w {
            for y in 0..h {
                let u = (cx - (cx - x).abs()) as f64 / cx as f64;
                let a = ftol(u * u * u * pbf);
                let mut b = ftol((1.0 - u) * paf);
                if x > cx {
                    b = -b;
                }
                let sy = y.saturating_add(a).clamp(0, h - 1);
                let sx = x.saturating_sub(b).clamp(0, w - 1);
                map[(w * y + x) as usize] = sy * w + sx;
            }
        }
        map
    }

    /// 0x4b8b9a39: rings of width `n` turning alternately by `±a`.
    pub fn m8(&self, a: f32, b: f32, n: i32) -> Vec<i32> {
        // Rings at least a pixel wide (a panel can ask for 0; the original's are 10%
        // of the height).
        let n = n.max(1);
        let half = n >> 1;
        let hf = half as f64;
        self.polar(|dxp, dyp| {
            let r = Self::dist(dxp, dyp) - b as f64;
            let theta = Self::angle(dxp, dyp).fadd(a as f64);
            let k = ftol(r);
            let (q, mut m) = (k.wrapping_div(n), k.wrapping_rem(n));
            if m > half {
                m = n - m;
            }
            let s = m as f64 / hf;
            let s2 = s * s * a as f64;
            let theta = if q % 2 == 0 { theta + s2 } else { theta - s2 };
            (r > 0.0).then_some((theta, r))
        })
    }

    /// 0x4b8b9bde: rotation and radius both scaled by the distance from `w/4`.
    pub fn m9(&self, a: f32, b: f32) -> Vec<i32> {
        let q4 = (self.sw >> 2) as f64;
        let s = ((self.sw >> 1) + (self.sw >> 2)) as f64;
        self.polar(|dxp, dyp| {
            let d = Self::dist(dxp, dyp);
            let g = (q4 - d) / s;
            let r = b as f64 * g + d;
            let theta = Self::angle(dxp, dyp).fadd(a as f64 * g);
            (r > 0.0).then_some((theta, r))
        })
    }
}
