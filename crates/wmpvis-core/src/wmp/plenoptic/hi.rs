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
//! Smooth motion (`HiCanvas::set_step`): each render is a step `s` of a frame, so
//! each pass is its frame's share: the blur `s` of the variance and of the loss,
//! the zoom `zoom^s`, the lines' and sprites' paint `s` of theirs (the rings blend
//! `s` of the way theirs do: as much paint, spread along their movement).
//!
//! Rows are bottom-up, like the original's DIB.

use super::Audio;
use super::particles::Particles;
use std::sync::Arc;

use crate::raster;
use crate::record::{Bars, Painter, Pass, Recorder, Scratch, Sprites, cwrite, op, paint_now};
use crate::wmp::fblur::{FBlur, Finish, Px};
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
    /// The main canvas (+0x708), native size; picture 0 in a recording.
    pub t: Vec<Px>,
    /// The Smokey layers' canvas (each layer's own in the original; both are wholly
    /// redrawn from the main canvas every frame, so one serves); picture 1.
    c: Vec<Px>,
    /// The blur's rows blurred across.
    s1: Vec<Px>,
    /// The blur, copying and in place.
    passes: [FBlur; 2],
    /// Recording for the GPU (`record`): the canvases stay empty.
    pub rec: Option<Recorder>,
    /// The painters' scratch, drawing now.
    pool: crate::par::Spin<Vec<Scratch>>,
    /// The sprites' brightness by distance (`record::Sprites::lut`).
    cone: Option<Arc<Vec<u32>>>,
    /// Smooth motion's step (1: a whole frame a render).
    step: f64,
}

/// The pictures' numbers in a recording.
const MAIN: u8 = 0;
const LAYER: u8 = 1;

impl HiCanvas {
    pub fn new(hi: Hi, lw: i32, lh: i32, record: bool, step: f64) -> Self {
        let n = if record { 0 } else { (hi.nw * hi.nh) as usize };
        let rec = record.then(|| {
            let mut r = Recorder::default();
            r.pass(Pass::CReset { w: hi.nw as u32, h: hi.nh as u32, n: 2 });
            r
        });
        Self {
            hi,
            lw,
            lh,
            t: vec![[0; 4]; n],
            c: Vec::new(),
            s1: vec![[0; 4]; n],
            passes: Self::blurs(hi, step),
            rec,
            pool: Default::default(),
            cone: None,
            step,
        }
    }

    /// The blur's passes, copying and in place, for a step of a frame.
    fn blurs(hi: Hi, step: f64) -> [FBlur; 2] {
        let k2 = |v: f64| FBlur::new(v * step * hi.kx * hi.kx, v * step * hi.ky * hi.ky, false);
        [k2(0.5), k2(1.0)]
    }

    /// Smooth motion: each render a `step` of a frame (1: a whole one).
    pub fn set_step(&mut self, step: f64) {
        if step != self.step {
            self.step = step;
            self.passes = Self::blurs(self.hi, step);
            self.cone = None;
        }
    }

    /// The reference box's corner on the logical surface (it is centred).
    fn origin(&self) -> (f64, f64) {
        ((self.lw - self.hi.rw) as f64 * 0.5, (self.lh - self.hi.rh) as f64 * 0.5)
    }

    /// Draws `p` on picture `pic` (now, or recorded).
    fn paint(&mut self, pic: u8, p: Painter) {
        if let Some(rec) = &mut self.rec {
            return rec.paint(pic, p);
        }
        let buf = if pic == MAIN { &mut self.t } else { &mut self.c };
        paint_now(buf, self.hi.nw as usize, &p, &self.pool);
    }

    /// 0x4b8cf117 scaled: the main canvas blurred into the layer canvas
    /// (`in_place` false) or into itself, each channel less the pass's loss.
    pub fn blur(&mut self, fade: u8, in_place: bool) {
        let _t = crate::profile::span("blur (plenoptic)");
        let (w, h) = (self.hi.nw as usize, self.hi.nh as usize);
        let loss = if in_place { 2.0 * fade as f32 + 0.75 } else { fade as f32 + 0.375 };
        let loss = (loss as f64 * self.step * 256.0).round().min(65280.0) as u16;
        let blur = &self.passes[in_place as usize];
        if let Some(rec) = &mut self.rec {
            return rec.pass(blur.pass(MAIN, if in_place { MAIN } else { LAYER }, Finish::Loss(loss)));
        }
        if !in_place && self.c.len() != w * h {
            self.c = vec![[0; 4]; w * h];
        }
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
        let inv = if self.step == 1.0 { 1.0 / zoom } else { 1.0 / zoom.powf(self.step) };
        // Each column's and row's source (1/256), made here; the pass is integer.
        let xs: Vec<(usize, usize, u32)> = (0..w).map(|x| cell(fix(cx + (x as f64 - cx) * inv), w)).collect();
        let ys: Vec<(usize, usize, u32)> = (0..h).map(|y| cell(fix(cy + (y as f64 - cy) * inv), h)).collect();
        if let Some(rec) = &mut self.rec {
            let cells = |v: Vec<(usize, usize, u32)>| {
                Arc::new(v.into_iter().map(|(a, b, f)| [a as u32, b as u32, f]).collect())
            };
            return rec.pass(Pass::CSample { src: LAYER, dst: MAIN, xs: cells(xs), ys: cells(ys) });
        }
        let src = &self.c;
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
    /// canvas, each pixel once by its largest coverage. Bands of rows each draw
    /// their part of every segment.
    fn polyline(&mut self, pts: &[(f64, f64)], c: u32, op: Op) {
        let _t = crate::profile::span("polyline");
        let (kx, ky, k) = (self.hi.kx, self.hi.ky, self.hi.k());
        let segs: Vec<[f64; 4]> =
            pts.windows(2).map(|p| [p[0].0 * kx, p[0].1 * ky, p[1].0 * kx, p[1].1 * ky]).collect();
        let (w, nh) = (self.hi.nw as usize, self.hi.nh);
        let reach = k * 0.5 + 1.0;
        let c = lanes(c);
        self.paint(
            LAYER,
            Arc::new(move |(y0, y1), s: &mut Scratch| {
                let n = (y1 - y0) as usize * w;
                if s.cov.len() < n {
                    s.cov.resize(n, 0);
                }
                s.touched.clear();
                let (top, bottom) = (y0 as f64 - reach, y1 as f64 + reach);
                for &[x0, sy0, x1, sy1] in &segs {
                    if sy0.max(sy1) < top || sy0.min(sy1) > bottom {
                        continue;
                    }
                    raster::segment_pixels((w as i32, nh), (y0, y1), (x0, sy0, x1, sy1), k, |x, y, a| {
                        // Coverage in 1/65535.
                        let a = (a * 65535.0 + 0.5) as u16;
                        if a == 0 {
                            return;
                        }
                        let i = (y - y0) as usize * w + x as usize;
                        let p = &mut s.cov[i];
                        if *p == 0 {
                            s.touched.push(i as u32);
                        }
                        *p = (*p).max(a);
                    });
                }
                let base = y0 as u32 * w as u32;
                for &i in &s.touched {
                    let a = std::mem::take(&mut s.cov[i as usize]) as f32 / 65535.0;
                    s.writes.push(match op {
                        // In 1/256, saturating at 255.
                        Op::Add(n) => {
                            let add = |k: usize| ((a * n * c[k] * 256.0 + 0.5) as u32).min(65280);
                            cwrite(base + i, op::ADD, 0, [add(0), add(1), add(2), 0])
                        }
                        Op::Average(t) => {
                            cwrite(base + i, op::BLEND, raster::cov16(a * t), [0, 1, 2, 3].map(|k| c[k] as u32 * 256))
                        }
                    });
                }
            }),
        );
    }

    /// Smokey Circles' four waveform rings (0x4b8d013a), on the layer canvas.
    pub fn circles(&mut self, a: &Audio, c0: u32, c1: u32, [r0, r1]: [f64; 2]) {
        let (ox, oy) = self.origin();
        let (fw, fh) = ((self.hi.rw - 1) as f64, (self.hi.rh - 1) as f64);
        for (cx, r, ch, color) in [(0.35, r0, 0, c0), (0.35, r1, 0, c0), (0.65, r0, 1, c1), (0.65, r1, 1, c1)] {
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
            self.polyline(&pts, color, Op::Average(0.9 * self.step as f32));
        }
    }

    /// Smokey Lines' four waveforms (0x4b8d0219) across the whole surface.
    pub fn lines(&mut self, a: &Audio, [c0, c1]: [u32; 2]) {
        let (_, oy) = self.origin();
        let fw = (self.lw - 1) as f64;
        let fh = (self.hi.rh - 1) as f64;
        for (cy, ch, color) in [(0.25, 0, c0), (0.26, 0, c0), (0.75, 1, c1), (0.74, 1, c1)] {
            let pts: Vec<(f64, f64)> = (0..=1024)
                .map(|i| {
                    let x = i as f64 * 0.0009765625;
                    let y = a.wave(ch, i & 0x3ff) as f64 * 0.5 * 0.00390625 + cy - cy * 0.5;
                    (x * fw, oy + y * fh)
                })
                .collect();
            // Segments a quarter pixel long: every pixel is added at least twice.
            self.polyline(&pts, color, Op::Add(2.0 * self.step as f32));
        }
    }

    /// Vox's spectrum (0x4b8d02fd) per native column: bins spread over the surface's
    /// width, bars the reference height, every second row plotted (half strength).
    /// In integers (`record::Bars`), so the GPU draws them alike.
    pub fn spectrum(&mut self, a: &Audio, colors: [u32; 2]) {
        let _t = crate::profile::span("spectrum");
        let hi = self.hi;
        let scale = 2048.0 / self.lw as f64;
        let amp = hi.rh as f64 * 0.001953125;
        let mid = ftol((self.lw - 1) as f64 * 0.5) as f64;
        let ym = ftol((self.lh - 1) as f64 * 0.5) as f64 + 0.5;
        let lw = self.lw;
        let q = |v: f64| (v * 256.0).round() as i32;
        // Each column's bar: its top and bottom (native rows) and half height.
        let cols = (0..hi.nw)
            .map(|nx| {
                let lx = hi.lx(nx);
                if lx < 0.5 || lx > (lw - 1) as f64 - 0.5 {
                    return [0; 3];
                }
                let i = lx - mid;
                let bin = if i < 0.0 { 1 } else { 0x401 } + ftol(i.abs() * scale) as usize;
                let v = a.freq(bin) as f64 * amp;
                let d = v - 0.5;
                if d <= 0.0 {
                    return [0; 3];
                }
                [q((ym - d) * hi.ky), q((ym + d) * hi.ky), q(v)]
            })
            .collect();
        let rows = (0..hi.nh).map(|ny| q(((ny as f64 + 0.5) / hi.ky - ym).abs()) as u32).collect();
        let [c0, c1] = colors.map(|c| [0, 1, 2].map(|k| ((c >> (8 * k)) & 255) as i32));
        let bars = Arc::new(Bars { cols, rows, c0, c1 });
        if let Some(rec) = &mut self.rec {
            return rec.pass(Pass::CBars { pic: MAIN, bars });
        }
        let w = hi.nw as usize;
        self.paint(
            MAIN,
            Arc::new(move |(b0, b1), s: &mut Scratch| {
                for ny in b0..b1 {
                    for nx in 0..w {
                        if let Some((t, [r, g, b])) = bars.at(nx, ny) {
                            s.writes.push(cwrite((ny as usize * w + nx) as u32, op::BLEND, t, [r, g, b, 0]));
                        }
                    }
                }
            }),
        );
    }

    /// The particles' sprites: an orange cone `rw / 32` across at each, a grey one
    /// at its reflection, added tinted (0x4b8cf528, mode Add). In integers
    /// (`record::Sprites`), so the GPU draws them alike.
    pub fn particles(&mut self, p: &Particles) {
        let _t = crate::profile::span("particles");
        let hi = self.hi;
        let (ox, oy) = self.origin();
        let (rw, rh) = (hi.rw as f64, hi.rh as f64);
        let size = (hi.rw / 32) as f64;
        let rad = (hi.rw / 32 / 2) as f64;
        // Positions in 1/64 of a logical pixel.
        const Q: f64 = 64.0;
        let rq = (rad * Q) as i32;
        let step = self.step;
        let lut = self
            .cone
            .get_or_insert_with(|| {
                // Brightness falls from 255 at the centre to 0 at the radius (a step's
                // share of it in smooth motion).
                let r2 = rq * rq;
                let g = |d2: i32| ((255.0 - (d2 as f64).sqrt() / rq as f64 * 255.0) * 256.0 * step + 0.5) as u32;
                Arc::new((0..=r2).map(g).collect())
            })
            .clone();
        let at = |n: i32, k: f64| ((n as f64 + 0.5) / k * Q).round() as i32;
        let span = |c: f64, k: f64, n: i32| {
            let a = (((c - rad) * k).floor() as i32 - 1).clamp(0, n);
            let b = (((c + rad) * k).ceil() as i32 + 1).clamp(0, n);
            a as u32 | (b as u32) << 16
        };
        // The corner is truncated; the cone's centre is the pixel half the size in,
        // at `corner + size/2` on average.
        let list = (0..p.len())
            .rev()
            .flat_map(|i| p.sprites(i))
            .map(|(x, y, tint, mirror)| {
                let (cx, cy) = (ox + rw * x + size * 0.5, oy + rh * y + size * 0.5);
                let c = |v: f64| (v * Q).round() as i32 as u32;
                [c(cx), c(cy), tint & 0xffffff | (mirror as u32) << 24, span(cx, hi.kx, hi.nw), span(cy, hi.ky, hi.nh)]
            })
            .collect();
        let sprites = Arc::new(Sprites {
            xs: (0..hi.nw).map(|n| at(n, hi.kx)).collect(),
            ys: (0..hi.nh).map(|n| at(n, hi.ky)).collect(),
            r2: rq * rq,
            lut,
            list,
        });
        if let Some(rec) = &mut self.rec {
            return rec.pass(Pass::CSprites { pic: MAIN, sprites });
        }
        let w = hi.nw as usize;
        self.paint(MAIN, Arc::new(move |rows, s: &mut Scratch| sprites.paint(rows, w, s)));
    }

    /// The black frame (0x4b8d1255): the outermost logical pixel all round.
    pub fn frame(&mut self) {
        let _t = crate::profile::span("present");
        let hi = self.hi;
        // How much of native pixel n lies in the first or last logical pixel, in
        // 1/256.
        let edge = move |n: i32, size: i32, k: f64| {
            let (a, b) = (n as f64, n as f64 + 1.0);
            let near = (k.min(b) - a).clamp(0.0, 1.0);
            let far = (b - (size as f64 - k).max(a)).clamp(0.0, 1.0);
            (near.max(far) * 256.0 + 0.5) as u32
        };
        let bx = hi.kx.ceil() as i32;
        self.paint(
            MAIN,
            Arc::new(move |(b0, b1), s: &mut Scratch| {
                for ny in b0..b1 {
                    let ey = edge(ny, hi.nh, hi.ky);
                    let mut dim = |nx: i32| {
                        let e = ey.max(edge(nx, hi.nw, hi.kx));
                        if e > 0 {
                            s.writes.push(cwrite((ny * hi.nw + nx) as u32, op::SCALE, e, [0; 4]));
                        }
                    };
                    if ey > 0 {
                        (0..hi.nw).for_each(&mut dim);
                    } else {
                        (0..bx.min(hi.nw)).chain((hi.nw - bx).max(0)..hi.nw).for_each(&mut dim);
                    }
                }
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wmp::fblur::levels;

    /// The blur spreads a point as far as the variance says and keeps its mass (away
    /// from the edges): once copying, twice in place.
    #[test]
    fn blur_spreads_by_the_variance() {
        for (nw, nh) in [(300, 220), (1920, 1080)] {
            let (lw, lh, hi) = Hi::fit(nw, nh, (256, 192));
            for in_place in [false, true] {
                let mut h = HiCanvas::new(hi, lw, lh, false, 1.0);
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
        let mut h = HiCanvas::new(hi, lw, lh, false, 1.0);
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
        let k = crate::wmp::plenoptic::Looks::default();
        t("circles", &mut |h| h.circles(&a, 0xff0000ff, 0xff00ff00, k.circle_radius));
        t("lines", &mut |h| h.lines(&a, k.line_colors));
        t("spectrum", &mut |h| h.spectrum(&a, k.vox_colors));
        t("frame", &mut |h| h.frame());
    }
}
