//! Enhanced mode: the picture at the window's own resolution.
//!
//! Everything Battery computes stays in *logical* pixels: a surface of the shape of
//! the window, as large as the chosen resolution (`RESOLUTIONS`) at that shape. The
//! picture itself is `kx`×`ky` times larger (the native size), so what the original
//! moves, draws and blurs by one pixel moves, draws and blurs by `k` here:
//!
//! - movement maps are computed per native pixel from the logical formulas at full
//!   precision, and sampled bilinearly;
//! - the blur spreads as far per frame as the original's 5-pixel cross does (a
//!   Gaussian of the same variance, `0.4·k²` per axis), and fades the same;
//! - effects draw anti-aliased lines `k` wide and round dots of a logical pixel's
//!   area, in palette indices.
//!
//! Logical coordinates come in two kinds. Pixel indices (integers, as the map
//! formulas and the border lines use them) name a pixel whose centre is at
//! `(x + 0.5)·k`. Positions the original truncates to a pixel (`ftol`) are points,
//! at `x·k`.

use super::engine::Engine;
use crate::raster::{self, Bytes, Canvas};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hi {
    /// The picture's (native) size.
    pub nw: i32,
    pub nh: i32,
    /// Native pixels per logical pixel, across and down.
    pub kx: f64,
    pub ky: f64,
    /// The reference size: what sizes that set a scale (a pull's strength, a wave's
    /// period, a ray's length) are measured against, where the original measures
    /// them against its surface. Sizes that mark the extent (the centre, the edges)
    /// are the logical size's.
    pub rw: i32,
    pub rh: i32,
}

impl Hi {
    /// The logical size and the mode for a `nw`×`nh` window, against a reference size
    /// `rw`×`rh`: the reference scaled to fit, its longer side extended to the window's shape.
    pub fn fit(nw: i32, nh: i32, (rw, rh): (i32, i32)) -> (i32, i32, Hi) {
        let k = (nw as f64 / rw as f64).min(nh as f64 / rh as f64);
        let lw = ((nw as f64 / k).round() as i32).max(8);
        let lh = ((nh as f64 / k).round() as i32).max(8);
        (lw, lh, Hi { nw, nh, kx: nw as f64 / lw as f64, ky: nh as f64 / lh as f64, rw, rh })
    }

    /// The width of a logical pixel.
    pub fn k(&self) -> f64 {
        self.kx.min(self.ky)
    }

    /// The logical pixel index at native pixel `n`'s centre.
    pub fn lx(&self, n: i32) -> f64 {
        (n as f64 + 0.5) / self.kx - 0.5
    }

    pub fn ly(&self, n: i32) -> f64 {
        (n as f64 + 0.5) / self.ky - 0.5
    }
}

/// The blur's 1-D kernel: a sampled Gaussian whose variance is `var` native pixels²,
/// its weights summing to 1.
fn kernel(var: f64) -> Vec<f32> {
    let make = |s: f64| {
        let r = (3.0 * s).ceil().max(1.0) as i32;
        let w: Vec<f64> = (-r..=r).map(|i| (-(i * i) as f64 / (2.0 * s * s)).exp()).collect();
        let sum: f64 = w.iter().sum();
        w.into_iter().map(|v| v / sum).collect::<Vec<f64>>()
    };
    let variance = |w: &[f64]| {
        let r = (w.len() / 2) as f64;
        w.iter().enumerate().map(|(i, v)| (i as f64 - r).powi(2) * v).sum::<f64>()
    };
    // Sampling changes the variance a little at small sizes: find the σ that gives it.
    let (mut lo, mut hi) = (0.05f64, var.sqrt() * 2.0 + 1.0);
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if variance(&make(mid)) < var {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    make(0.5 * (lo + hi)).into_iter().map(|v| v as f32).collect()
}

/// The enhanced engine's state that only depends on the size.
#[derive(Default)]
pub(super) struct HiState {
    /// Horizontal and vertical blur kernels, and the size they were made for.
    kernels: Option<(Hi, Vec<f32>, Vec<f32>)>,
    /// The blur's intermediate rows.
    tmp: Vec<f32>,
}

impl Engine {
    fn hi(&self) -> Hi {
        self.hi.expect("enhanced")
    }

    fn bytes(&mut self) -> Bytes<'_> {
        let hi = self.hi();
        Bytes { w: hi.nw, h: hi.nh, px: &mut self.a }
    }

    /// The width of lines.
    fn stroke(&self) -> f64 {
        self.hi().k()
    }

    /// A point the original truncates to a pixel, in native coordinates.
    fn point(&self, x: f64, y: f64) -> (f64, f64) {
        let hi = self.hi();
        (x * hi.kx, y * hi.ky)
    }

    /// Pixel `(x, y)`'s whole square.
    pub fn hi_cell(&mut self, x: i32, y: i32, c: u8) {
        let hi = self.hi();
        let (x0, y0) = (x as f64 * hi.kx, y as f64 * hi.ky);
        raster::fill_rect(&mut self.bytes(), x0, y0, x0 + hi.kx, y0 + hi.ky, c as u32);
    }

    /// A dot at a point, as large as a logical pixel (in area).
    pub fn hi_dot(&mut self, x: f64, y: f64, c: u8) {
        let (px, py) = self.point(x, y);
        let d = self.stroke() * core::f64::consts::FRAC_2_SQRT_PI; // √(4/π)
        raster::disc(&mut self.bytes(), px, py, d, c as u32);
    }

    /// A line between points; with `clamp` the ends are kept on the surface first
    /// (0x4b8c2bc1's clamp to the edge pixels).
    pub fn hi_line(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c: u8, clamp: bool) {
        let (w, h) = (self.w as f64, self.h as f64);
        let cx = |x: f64| if clamp { x.clamp(0.5, w - 0.5) } else { x };
        let cy = |y: f64| if clamp { y.clamp(0.5, h - 0.5) } else { y };
        let (ax, ay) = self.point(cx(x0), cy(y0));
        let (bx, by) = self.point(cx(x1), cy(y1));
        let k = self.stroke();
        raster::line(&mut self.bytes(), ax, ay, bx, by, k, c as u32);
    }

    /// The four border lines (the edge pixels all round).
    pub fn hi_border(&mut self, c: u8) {
        let hi = self.hi();
        let (w, h) = (hi.nw as f64, hi.nh as f64);
        let c = c as u32;
        let mut b = self.bytes();
        raster::fill_rect(&mut b, 0.0, 0.0, w, hi.ky, c);
        raster::fill_rect(&mut b, w - hi.kx, hi.ky, w, h, c);
        raster::fill_rect(&mut b, 0.0, h - hi.ky, w - hi.kx, h, c);
        raster::fill_rect(&mut b, 0.0, hi.ky, hi.kx, h - hi.ky, c);
    }

    /// CWaveEdge: `top` along the top edge (left to right) and down the left, `bottom`
    /// along the bottom and down the right, read at each native pixel's logical
    /// position, between samples.
    pub fn hi_wave_edge(&mut self, top: &[u8; 1024], bottom: &[u8; 1024]) {
        let hi = self.hi();
        let (w, h) = (self.w, self.h);
        let at = |s: &[u8; 1024], p: f64| {
            let p = p.max(0.0);
            let i = p.floor() as usize;
            let f = (p - i as f64) as f32;
            let (a, b) = (s[i % 1024] as f32, s[(i + 1) % 1024] as f32);
            ((a + (b - a) * f + 0.5) as u32).min(255)
        };
        let mut b = self.bytes();
        let (kx, ky) = (hi.kx, hi.ky);
        let cover = |n: i32, a: f64, z: f64| ((z.min(n as f64 + 1.0) - a.max(n as f64)).clamp(0.0, 1.0)) as f32;
        let rows = ky.ceil() as i32;
        let cols = kx.ceil() as i32;
        for x in 0..hi.nw {
            let p = hi.lx(x).min((w - 2) as f64);
            let (t, u) = (at(top, p), at(bottom, p));
            for j in 0..rows {
                b.blend(x, j, t, cover(j, 0.0, ky));
                let y = hi.nh - 1 - j;
                b.blend(x, y, u, cover(y, hi.nh as f64 - ky, hi.nh as f64));
            }
        }
        for y in 0..hi.nh {
            let p = hi.ly(y).min((h - 2) as f64);
            let (l, r) = (at(top, p), at(bottom, p));
            for j in 0..cols {
                b.blend(j, y, l, cover(j, 0.0, kx));
                let x = hi.nw - 1 - j;
                b.blend(x, y, r, cover(x, hi.nw as f64 - kx, hi.nw as f64));
            }
        }
    }

    /// 0x4b8c2c43 at full precision: `n` steps from (x0, y0) to (x1, y1) round the
    /// pivot (px, py), all points. The original's angle for a vertical offset (0) is
    /// not kept: such arcs turn the right way.
    #[allow(clippy::too_many_arguments)]
    pub fn hi_arc(
        &mut self,
        (x0, y0): (f64, f64),
        (x1, y1): (f64, f64),
        (px, py): (f64, f64),
        n: i32,
        c0: u8,
        c1: u8,
        lines: bool,
        mode: u8,
    ) {
        use core::f64::consts::{PI, TAU};
        if n <= 0 {
            return;
        }
        let nf = n as f64;
        let cstep = (c1 as i32 - c0 as i32) as f64 / nf;
        let (dx0, dy0, dx1, dy1) = (x0 - px, y0 - py, x1 - px, y1 - py);
        let r0 = (dx0 * dx0 + dy0 * dy0).sqrt();
        let r1 = (dx1 * dx1 + dy1 * dy1).sqrt();
        let dr = r1 - r0;
        let angle = |dx: f64, dy: f64| {
            let a = dy.atan2(dx);
            if a < 0.0 { a + TAU } else { a }
        };
        let a0 = angle(dx0, dy0);
        let mut d = angle(dx1, dy1) - a0;
        let wrap = match mode {
            1 => true,
            2 => false,
            4 => d < PI,
            _ => d >= PI,
        };
        if wrap {
            d = -(TAU - d);
        }
        let (astep, tstep) = (d / nf, PI / (nf + nf));
        let (mut lx, mut ly) = (x0, y0);
        for i in 0..n {
            let (t, a) = (i as f64 * tstep, a0 + i as f64 * astep);
            let c = (c0 as f64 + i as f64 * cstep) as i32 as u8;
            let rad = t.sin() * dr + r0;
            let (x, y) = (a.cos() * rad + px, a.sin() * rad + py);
            if lines {
                self.hi_line(lx, ly, x, y, c, true);
                (lx, ly) = (x, y);
            } else {
                self.hi_dot(x, y, c);
            }
        }
    }

    /// The blur at native size: each pixel the average of its neighbourhood (the
    /// original's 5-pixel cross scaled by `k`: a Gaussian of variance 0.4·k² per axis,
    /// wrapping round the edges as the original does), rounded down as its
    /// `sum / 5` does on average, then through the ring.
    pub fn hi_blur(&mut self, ring: &[u8; 0x500]) {
        core::mem::swap(&mut self.a, &mut self.b);
        let hi = self.hi();
        let st = &mut self.hi_state;
        if st.kernels.as_ref().is_none_or(|(k, _, _)| *k != hi) {
            st.kernels = Some((hi, kernel(0.4 * hi.kx * hi.kx), kernel(0.4 * hi.ky * hi.ky)));
        }
        let (_, kh, kv) = st.kernels.as_ref().expect("made");
        let (w, h) = (hi.nw as usize, hi.nh as usize);
        st.tmp.resize(w * h, 0.0);
        let tmp = &mut st.tmp;
        let src = &self.b;
        // Across, each row wrapped round, a tap at a time over the whole row.
        let rh = kh.len() / 2;
        let mut row = vec![0f32; w + 2 * rh];
        for y in 0..h {
            let s = &src[y * w..][..w];
            if rh < w {
                for (r, &v) in row.iter_mut().zip(s[w - rh..].iter().chain(s).chain(&s[..rh])) {
                    *r = v as f32;
                }
            } else {
                for (i, r) in row.iter_mut().enumerate() {
                    *r = s[(i + w * (rh / w + 1) - rh) % w] as f32;
                }
            }
            let t = &mut tmp[y * w..][..w];
            t.fill(0.0);
            for (j, &k) in kh.iter().enumerate() {
                for (a, &v) in t.iter_mut().zip(&row[j..][..w]) {
                    *a += k * v;
                }
            }
        }
        // Down, wrapped round.
        let rv = kv.len() / 2;
        let mut acc = vec![0f32; w];
        for y in 0..h {
            acc.fill(0.1);
            for (j, &k) in kv.iter().enumerate() {
                let yy = (y + j + h * (rv / h + 1) - rv) % h;
                for (a, &t) in acc.iter_mut().zip(&tmp[yy * w..][..w]) {
                    *a += k * t;
                }
            }
            for (d, &a) in self.a[y * w..][..w].iter_mut().zip(&acc) {
                *d = ring[(a as usize).min(255) * 5];
            }
        }
    }

    /// The movement at native size: every pixel from its source position in the
    /// scratch surface, between pixels; during a transition, `t` of the way from
    /// the old map's position to the new one's.
    pub fn hi_remap(&mut self, map: &[[f32; 2]], old: Option<(&[[f32; 2]], f32)>) {
        core::mem::swap(&mut self.a, &mut self.b);
        let hi = self.hi();
        let (w, h) = (hi.nw as usize, hi.nh as usize);
        let (mx, my) = ((w - 1) as f32, (h - 1) as f32);
        let src = &self.b;
        for (i, d) in self.a.iter_mut().enumerate() {
            let [mut x, mut y] = map[i];
            if let Some((o, t)) = old {
                let [ox, oy] = o[i];
                x = ox + (x - ox) * t;
                y = oy + (y - oy) * t;
            }
            let (x, y) = (x.clamp(0.0, mx), y.clamp(0.0, my));
            let (x0, y0) = (x as usize, y as usize);
            let (fx, fy) = (x - x0 as f32, y - y0 as f32);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let p = |x: usize, y: usize| src[y * w + x] as f32;
            let top = p(x0, y0) + (p(x1, y0) - p(x0, y0)) * fx;
            let bot = p(x0, y1) + (p(x1, y1) - p(x0, y1)) * fx;
            *d = (top + (bot - top) * fy + 0.5) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_matches_the_cross() {
        for var in [0.4, 1.6, 6.4, 14.4] {
            let k = kernel(var);
            assert!((k.iter().sum::<f32>() - 1.0).abs() < 1e-5);
            let r = (k.len() / 2) as f64;
            let v: f64 = k.iter().enumerate().map(|(i, &w)| (i as f64 - r).powi(2) * w as f64).sum();
            assert!((v - var).abs() < 0.02 * var + 0.01, "{var}: {v}");
        }
    }

    #[test]
    fn fit_keeps_the_reference_scale() {
        let (w, h, hi) = Hi::fit(1920, 1080, (384, 288));
        assert_eq!((w, h), (512, 288));
        assert!((hi.kx - 3.75).abs() < 1e-9 && (hi.ky - 3.75).abs() < 1e-9);
        let (w, h, _) = Hi::fit(930, 1025, (384, 288));
        assert_eq!(w, 384);
        assert_eq!(h, (1025.0f64 / (930.0 / 384.0)).round() as i32);
    }
}
