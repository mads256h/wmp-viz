//! Plenoptic's enhanced mode: the canvas at the window's native size (see
//! `wmp::hires` for the logical/native scheme), each channel in 1/256 of a level
//! (`wmp::fblur`); the full-frame passes (blur, zoom, frame) in integer arithmetic.
//!
//! - The blur is the original's 4-neighbour average scaled by `k`: a Gaussian with
//!   its variance per axis (0.5 per pass copying into a layer's canvas, 1.0 in place,
//!   where each pixel reads its already blurred neighbours below and to the left; no
//!   drift either way), and the same loss per pass (the fade, doubled in place, plus
//!   what rounding the sum down loses on average: 0.375, 0.75 in place).
//! - Smokey's zoom samples between pixels; its waveforms are anti-aliased lines `k`
//!   wide, Vox's bars columns of native pixels, the particles' sprites cones drawn
//!   at full precision.
//! - Scales (the circles' and sprites' size, the waveforms' and bars' amplitude, the
//!   particles' projection) are the reference size's (256×192), placed at the
//!   centre; extents (the lines' and spectrum's span, the frame) the logical
//!   surface's, the window's shape.
//!
//! Rows are bottom-up, like the original's DIB.

use super::Audio;
use super::particles::Particles;
use crate::raster;
use crate::wmp::fblur::{FBlur, Finish, Px, levels, px};
use crate::wmp::hires::{Hi, bilerp, cell, fix, par_bands};
use crate::x87::{fcos, fsin, ftol};

fn lanes(c: u32) -> [f32; 4] {
    [0, 8, 16, 24].map(|s| ((c >> s) & 0xff) as f32)
}

/// How a line's colour combines with the canvas, by its coverage.
#[derive(Clone, Copy)]
enum Op {
    /// Mode Add, `n` plots deep: `p + n·c`, saturating.
    Add(f32),
    /// Mode Average: `s` of the way to `c` (`1 − 2⁻ⁿ` for `n` plots).
    Average(f32),
}

/// The canvas and what the drawing keeps between frames.
pub(super) struct HiCanvas {
    pub hi: Hi,
    /// The logical size.
    pub lw: i32,
    pub lh: i32,
    /// The main canvas (+0x708), native size.
    pub t: Vec<Px>,
    /// The Smokey layers' canvas (each layer's own in the original; both are wholly
    /// redrawn from the main canvas every frame, so one serves).
    c: Vec<Px>,
    /// The blur's rows blurred across.
    s1: Vec<Px>,
    /// The blur, copying and in place.
    passes: [FBlur; 2],
}

impl HiCanvas {
    pub fn new(hi: Hi, lw: i32, lh: i32) -> Self {
        let n = (hi.nw * hi.nh) as usize;
        let k2 = |v: f64| FBlur::new(v * hi.kx * hi.kx, v * hi.ky * hi.ky, false);
        Self { hi, lw, lh, t: vec![[0; 4]; n], c: Vec::new(), s1: vec![[0; 4]; n], passes: [k2(0.5), k2(1.0)] }
    }

    /// The reference box's corner on the logical surface (it is centred).
    fn origin(&self) -> (f64, f64) {
        ((self.lw - self.hi.rw) as f64 * 0.5, (self.lh - self.hi.rh) as f64 * 0.5)
    }

    /// 0x4b8cf117 scaled: the main canvas blurred into the layer canvas
    /// (`in_place` false) or into itself, each channel less the pass's loss.
    pub fn blur(&mut self, fade: u8, in_place: bool) {
        let _t = crate::profile::span("blur (plenoptic)");
        let (w, h) = (self.hi.nw as usize, self.hi.nh as usize);
        let loss = if in_place { 2.0 * fade as f32 + 0.75 } else { fade as f32 + 0.375 };
        let loss = (loss * 256.0).round().min(65280.0) as u16;
        if !in_place && self.c.len() != w * h {
            self.c = vec![[0; 4]; w * h];
        }
        let blur = &self.passes[in_place as usize];
        blur.across(&self.t, &mut self.s1, w);
        let dst = if in_place { &mut self.t } else { &mut self.c };
        blur.down(&self.s1, dst, w, h, Finish::Loss(loss));
    }

    /// 0x4b8cefa5 between pixels: the layer canvas magnified by `zoom` about the
    /// centre into the main canvas.
    pub fn zoom(&mut self, zoom: f64) {
        let _t = crate::profile::span("zoom");
        let (w, h) = (self.hi.nw as usize, self.hi.nh as usize);
        let hi = self.hi;
        let cx = ((self.lw / 2) as f64 + 0.5) * hi.kx - 0.5;
        let cy = ((self.lh / 2) as f64 + 0.5) * hi.ky - 0.5;
        let inv = 1.0 / zoom;
        let src = &self.c;
        // Each column's and row's source (1/256), made here; the pass is integer.
        let xs: Vec<(usize, usize, u32)> = (0..w).map(|x| cell(fix(cx + (x as f64 - cx) * inv), w)).collect();
        let ys: Vec<(usize, usize, u32)> = (0..h).map(|y| cell(fix(cy + (y as f64 - cy) * inv), h)).collect();
        par_bands(&mut self.t, w, |y0, band| {
            for (r, row) in band.chunks_mut(w).enumerate() {
                let (i0, i1, fy) = ys[y0 + r];
                let (r0, r1) = (&src[i0 * w..][..w], &src[i1 * w..][..w]);
                for (d, &(x0, x1, fx)) in row.iter_mut().zip(&xs) {
                    let (a, b, c, e) = (r0[x0], r0[x1], r1[x0], r1[x1]);
                    *d = core::array::from_fn(|k| {
                        bilerp(a[k] as u32, b[k] as u32, c[k] as u32, e[k] as u32, fx, fy) as u16
                    });
                }
            }
        });
    }

    /// The anti-aliased polyline through `pts` (logical points) onto the layer
    /// canvas, each pixel once by its largest coverage (gathered in the unused alpha
    /// lane). Bands of rows run in parallel, each drawing its part of every segment.
    fn polyline(&mut self, pts: &[(f64, f64)], c: u32, op: Op) {
        let _t = crate::profile::span("polyline");
        let (kx, ky, k) = (self.hi.kx, self.hi.ky, self.hi.k());
        let segs: Vec<[f64; 4]> =
            pts.windows(2).map(|p| [p[0].0 * kx, p[0].1 * ky, p[1].0 * kx, p[1].1 * ky]).collect();
        let w = self.hi.nw as usize;
        let reach = k * 0.5 + 1.0;
        let c = lanes(c);
        par_bands(&mut self.c, w, |y0, band| {
            let bh = band.len() / w;
            let (top, bottom) = (y0 as f64 - reach, (y0 + bh) as f64 + reach);
            let mut touched = Vec::new();
            for &[x0, sy0, x1, sy1] in &segs {
                if sy0.max(sy1) < top || sy0.min(sy1) > bottom {
                    continue;
                }
                let rows = (y0 as i32, (y0 + bh) as i32);
                raster::segment_pixels((w as i32, self.hi.nh), rows, (x0, sy0, x1, sy1), k, |x, y, a| {
                    // Coverage in 1/65535, gathered in the unused alpha lane.
                    let a = (a * 65535.0 + 0.5) as u16;
                    if a == 0 {
                        return;
                    }
                    let i = (y as usize - y0) * w + x as usize;
                    let p = &mut band[i][3];
                    if *p == 0 {
                        touched.push(i);
                    }
                    *p = (*p).max(a);
                });
            }
            for i in touched {
                let a = std::mem::take(&mut band[i][3]) as f32 / 65535.0;
                band[i] = match op {
                    // In 1/256, saturating at 255.
                    Op::Add(n) => {
                        let p = band[i];
                        core::array::from_fn(|k| {
                            let add = (a * n * c[k] * 256.0 + 0.5) as u32;
                            if k == 3 { 0 } else { (p[k] as u32 + add).min(65280) as u16 }
                        })
                    }
                    Op::Average(s) => {
                        let mut p = levels(band[i]);
                        for k in 0..3 {
                            p[k] += a * s * (c[k] - p[k]);
                        }
                        px(p)
                    }
                };
            }
        });
    }

    /// Smokey Circles' four waveform rings (0x4b8d013a), on the layer canvas.
    pub fn circles(&mut self, a: &Audio, c0: u32, c1: u32) {
        let (ox, oy) = self.origin();
        let (fw, fh) = ((self.hi.rw - 1) as f64, (self.hi.rh - 1) as f64);
        for (cx, r, ch, color) in [(0.35, 0.25, 0, c0), (0.35, 0.255, 0, c0), (0.65, 0.25, 1, c1), (0.65, 0.255, 1, c1)]
        {
            let pts: Vec<(f64, f64)> = (0..=1024)
                .map(|i| {
                    let ang = i as f64 * std::f64::consts::TAU * 0.0009765625;
                    let rad = a.wave(ch, i & 0x3ff) as f64 * r * 0.00390625;
                    let x = fcos(ang).fmul(rad) + cx;
                    let y = fsin(ang).fmul(rad) + 0.5;
                    (ox + x * fw, oy + y * fh)
                })
                .collect();
            // A ring plots most pixels several times, each halving the way left.
            self.polyline(&pts, color, Op::Average(0.9));
        }
    }

    /// Smokey Lines' four waveforms (0x4b8d0219) across the whole surface.
    pub fn lines(&mut self, a: &Audio) {
        let (_, oy) = self.origin();
        let fw = (self.lw - 1) as f64;
        let fh = (self.hi.rh - 1) as f64;
        for (cy, ch, color) in
            [(0.25, 0, 0xffa00000), (0.26, 0, 0xffa00000), (0.75, 1, 0xff0000a0), (0.74, 1, 0xff0000a0)]
        {
            let pts: Vec<(f64, f64)> = (0..=1024)
                .map(|i| {
                    let x = i as f64 * 0.0009765625;
                    let y = a.wave(ch, i & 0x3ff) as f64 * 0.5 * 0.00390625 + cy - cy * 0.5;
                    (x * fw, oy + y * fh)
                })
                .collect();
            // Segments a quarter pixel long: every pixel is added at least twice.
            self.polyline(&pts, color, Op::Add(2.0));
        }
    }

    /// Vox's spectrum (0x4b8d02fd) per native column: bins spread over the surface's
    /// width, bars the reference height, every second row plotted (half strength).
    pub fn spectrum(&mut self, a: &Audio) {
        let _t = crate::profile::span("spectrum");
        let (c0, c1) = (lanes(0xffffa000), lanes(0xffffff00));
        let hi = self.hi;
        let scale = 2048.0 / self.lw as f64;
        let amp = hi.rh as f64 * 0.001953125;
        let mid = ftol((self.lw - 1) as f64 * 0.5) as f64;
        let ym = ftol((self.lh - 1) as f64 * 0.5) as f64 + 0.5;
        let w = hi.nw as usize;
        let lw = self.lw;
        par_bands(&mut self.t, w, |b0, band| {
            let b1 = (b0 + band.len() / w) as i32;
            for nx in 0..hi.nw {
                let lx = hi.lx(nx);
                if lx < 0.5 || lx > (lw - 1) as f64 - 0.5 {
                    continue;
                }
                let i = lx - mid;
                let bin = if i < 0.0 { 1 } else { 0x401 } + ftol(i.abs() * scale) as usize;
                let v = a.freq(bin) as f64 * amp;
                let d = v - 0.5;
                if d <= 0.0 {
                    continue;
                }
                let (y0, y1) = ((ym - d) * hi.ky, (ym + d) * hi.ky);
                let (na, nb) = ((y0.floor() as i32).max(b0 as i32), (y1.ceil() as i32).min(b1));
                for ny in na..nb {
                    let cov = ((y1.min(ny as f64 + 1.0) - y0.max(ny as f64)).clamp(0.0, 1.0) * 0.5) as f32;
                    let t = (((ny as f64 + 0.5) / hi.ky - ym).abs() / v).min(1.0) as f32;
                    let q = &mut band[(ny as usize - b0) * w + nx as usize];
                    let mut p = levels(*q);
                    for c in 0..3 {
                        let col = c0[c] + (c1[c] - c0[c]) * t;
                        p[c] += cov * (col - p[c]);
                    }
                    *q = px(p);
                }
            }
        });
    }

    /// The particles' sprites: an orange cone `rw / 32` across at each, a grey one
    /// at its reflection, added tinted (0x4b8cf528, mode Add).
    pub fn particles(&mut self, p: &Particles) {
        let _t = crate::profile::span("particles");
        let hi = self.hi;
        let (ox, oy) = self.origin();
        let (rw, rh) = (hi.rw as f64, hi.rh as f64);
        let size = (hi.rw / 32) as f64;
        let rad = (hi.rw / 32 / 2) as f64;
        let w = hi.nw as usize;
        // The corner is truncated; the cone's centre is the pixel half the size in,
        // at `corner + size/2` on average.
        let sprites: Vec<(f64, f64, [f32; 4], bool)> = (0..p.len())
            .rev()
            .flat_map(|i| p.sprites(i))
            .map(|(x, y, tint, mirror)| (ox + rw * x + size * 0.5, oy + rh * y + size * 0.5, lanes(tint), mirror))
            .collect();
        par_bands(&mut self.t, w, |b0, band| {
            let b1 = b0 + band.len() / w;
            for &(cx, cy, tint, mirror) in &sprites {
                let (na, nb) = (
                    ((cx - rad) * hi.kx).floor().max(0.0) as i32,
                    ((cx + rad) * hi.kx).ceil().min(hi.nw as f64) as i32,
                );
                let ma = ((cy - rad) * hi.ky).floor().max(b0 as f64) as i32;
                let mb = ((cy + rad) * hi.ky).ceil().min(b1 as f64) as i32;
                for ny in ma..mb {
                    let dy = (ny as f64 + 0.5) / hi.ky - cy;
                    for nx in na..nb {
                        let dx = (nx as f64 + 0.5) / hi.kx - cx;
                        let q = (dx * dx + dy * dy).sqrt() / rad;
                        if q > 1.0 {
                            continue;
                        }
                        let g = (255.0 - q * 255.0) as f32;
                        let s = if mirror {
                            [g; 4]
                        } else {
                            let o = g * (255.0 / 256.0);
                            [0.0, o * 0.5, o, 0.0]
                        };
                        // Added in 1/256 (`tint·s/256` levels), saturating at 255.
                        let q = &mut band[(ny as usize - b0) * w + nx as usize];
                        for c in 0..3 {
                            q[c] = (q[c] as u32 + (tint[c] * s[c] + 0.5) as u32).min(65280) as u16;
                        }
                    }
                }
            }
        });
    }

    /// The black frame (0x4b8d1255): the outermost logical pixel all round.
    pub fn frame(&mut self) {
        let _t = crate::profile::span("present");
        let hi = self.hi;
        let w = hi.nw as usize;
        // How much of native pixel n lies in the first or last logical pixel, in
        // 1/256.
        let edge = |n: i32, size: i32, k: f64| {
            let (a, b) = (n as f64, n as f64 + 1.0);
            let near = (k.min(b) - a).clamp(0.0, 1.0);
            let far = (b - (size as f64 - k).max(a)).clamp(0.0, 1.0);
            (near.max(far) * 256.0 + 0.5) as u32
        };
        let bx = hi.kx.ceil() as i32;
        for ny in 0..hi.nh {
            let ey = edge(ny, hi.nh, hi.ky);
            let mut dim = |nx: i32| {
                let e = ey.max(edge(nx, hi.nw, hi.kx));
                let p = &mut self.t[ny as usize * w + nx as usize];
                *p = p.map(|v| ((v as u32 * (256 - e) + 128) >> 8) as u16);
            };
            if ey > 0 {
                (0..hi.nw).for_each(&mut dim);
            } else {
                (0..bx.min(hi.nw)).chain((hi.nw - bx).max(0)..hi.nw).for_each(&mut dim);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The blur spreads a point as far as the variance says and keeps its mass (away
    /// from the edges): once copying, twice in place.
    #[test]
    fn blur_spreads_by_the_variance() {
        for (nw, nh) in [(300, 220), (1920, 1080)] {
            let (lw, lh, hi) = Hi::fit(nw, nh, (256, 192));
            for in_place in [false, true] {
                let mut h = HiCanvas::new(hi, lw, lh);
                let (w, hh) = (nw as usize, nh as usize);
                let (cx, cy) = (w / 2, hh / 2);
                h.t[cy * w + cx] = [65280; 4];
                // The pass without its loss (which would eat a point's spread-out mass).
                let mut out = vec![[0u16; 4]; w * hh];
                let b = &h.passes[in_place as usize];
                b.across(&h.t, &mut h.s1, w);
                b.down(&h.s1, &mut out, w, hh, Finish::Loss(0));
                if in_place {
                    b.across(&out, &mut h.s1, w);
                    b.down(&h.s1, &mut out, w, hh, Finish::Loss(0));
                }
                let (mut m, mut vx, mut vy) = (0.0, 0.0, 0.0);
                for (i, p) in out.iter().enumerate() {
                    let p = levels(*p);
                    let v = p[0] as f64;
                    let (x, y) = ((i % nw as usize) as f64 - cx as f64, (i / nw as usize) as f64 - cy as f64);
                    m += v;
                    vx += v * x * x;
                    vy += v * y * y;
                }
                let want = if in_place { 1.0 } else { 0.5 };
                let passes = if in_place { 2.0 } else { 1.0 };
                assert!((m / 255.0 - 1.0).abs() < 0.01, "{nw} in place {in_place}: mass {m}");
                assert!((vx / m / (want * passes * hi.kx * hi.kx) - 1.0).abs() < 0.05, "{nw}: x {}", vx / m);
                assert!((vy / m / (want * passes * hi.ky * hi.ky) - 1.0).abs() < 0.05, "{nw}: y {}", vy / m);
            }
        }
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    #[test]
    #[ignore]
    fn time_parts() {
        let (lw, lh, hi) = Hi::fit(1920, 1080, (256, 192));
        let mut h = HiCanvas::new(hi, lw, lh);
        let a = Audio { bytes: std::array::from_fn(|i| (i * 7 % 200) as u8) };
        let mut t = |name: &str, f: &mut dyn FnMut(&mut HiCanvas)| {
            let s = std::time::Instant::now();
            for _ in 0..20 {
                f(&mut h);
            }
            eprintln!("{name}: {:.2} ms", s.elapsed().as_secs_f64() * 50.0);
        };
        t("blur into", &mut |h| h.blur(4, false));
        t("blur in place", &mut |h| h.blur(4, true));
        t("zoom", &mut |h| h.zoom(1.05));
        t("circles", &mut |h| h.circles(&a, 0xff0000ff, 0xff00ff00));
        t("lines", &mut |h| h.lines(&a));
        t("spectrum", &mut |h| h.spectrum(&a));
        t("frame", &mut |h| h.frame());
    }
}
