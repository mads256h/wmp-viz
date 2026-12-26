//! Enhanced mode for the 8-bit feedback visualizations (Battery, Ambience): the
//! picture at the window's own resolution.
//!
//! Everything the visualization computes stays in *logical* pixels: a surface of the
//! shape of the window, as large as the chosen resolution at that shape. The
//! picture itself is `kx`×`ky` times larger (the native size), so what the original
//! moves, draws and blurs by one pixel moves, draws and blurs by `k` here:
//!
//! - movement maps are computed per native pixel from the logical formulas at full
//!   precision ([`trunc_mean`] standing in for their truncations), and sampled
//!   between pixels ([`remap`]);
//! - the blur spreads as far per frame as the original's 5-pixel cross does (a
//!   Gaussian of the same variance, `0.4·k²` per axis), and fades the same ([`Blur`]);
//! - shapes are anti-aliased lines `k` wide and round dots of a logical pixel's
//!   area, in palette indices ([`Pen`]; the palettes are gradients).
//!
//! Logical coordinates come in two kinds. Pixel indices (integers, as the map
//! formulas and edge lines use them) name a pixel whose centre is at `(x + 0.5)·k`.
//! Positions the original truncates to a pixel (`ftol`) are points, at `x·k`.
//!
//! The full-frame passes are integer arithmetic on integer tables (so a GPU can
//! repeat them exactly): positions in 1/256 pixel ([`Pos`]), the blur's weights in
//! 1/4096 ([`kernel_fixed`]), bilinear weights in 1/256 ([`bilerp`]). The tables
//! (maps, kernels) are made on the CPU, in floating point.

use std::sync::Arc;

use crate::raster::{Bytes, Canvas};
use crate::record::{Kernel, Pass, Rec, Recorder, Shape};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Hi {
    /// The picture's (native) size.
    pub nw: i32,
    pub nh: i32,
    /// Native pixels per logical pixel, across and down.
    pub kx: f64,
    pub ky: f64,
    /// The reference size: what sizes that set a scale (a pull's strength, a wave's
    /// period, an amplitude) are measured against, where the original measures them
    /// against its surface. Sizes that mark the extent (the centre, the edges) are
    /// the logical size's.
    pub rw: i32,
    pub rh: i32,
}

impl Hi {
    /// The logical size and the mode for a `nw`×`nh` window, against a reference size
    /// `rw`×`rh`: the reference scaled to fit, its longer side extended to the window's
    /// shape. Both are even, as every original size is: the map formulas centre on
    /// `w - cx`, which is `cx` only then.
    pub fn fit(nw: i32, nh: i32, (rw, rh): (i32, i32)) -> (i32, i32, Hi) {
        let k = (nw as f64 / rw as f64).min(nh as f64 / rh as f64);
        let even = |v: f64| ((v * 0.5).round() as i32 * 2).max(8);
        // At most 4× the reference either way: a window of extreme shape (2×300,
        // 641×17) would otherwise ask for a logical picture tens of thousands of
        // pixels long. Beyond that the picture is stretched instead.
        let (lw, lh) = (even(nw as f64 / k).min(4 * rw), even(nh as f64 / k).min(4 * rh));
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

    /// A native source position for a logical one (both pixel indices).
    pub fn native(&self, x: f64, y: f64) -> Pos {
        [fix((x + 0.5) * self.kx - 0.5), fix((y + 0.5) * self.ky - 0.5)]
    }
}

/// A position in 1/256 pixel.
pub(crate) type Pos = [i32; 2];

/// Smooth motion's view between frames: each pixel `part` (1/256) of the way from
/// itself to its map position (both in 1/256 of a native pixel), wrapping round
/// the short way; a displacement past `jump` (a mirror's, say) taken whole, a copy
/// staying a copy. The top rows (Alchemy's drift) stay.
#[derive(Clone, Copy, Default)]
pub struct Flow {
    /// 0: the map itself (frames).
    pub part: u32,
    pub jump: i32,
}

impl Flow {
    /// `part` (1/256) of the way, jumps as long as 32 logical pixels.
    pub fn new(hi: Hi, part: u32) -> Self {
        Self { part, jump: (JUMP * hi.k() * 256.0) as i32 }
    }

    #[inline(always)]
    pub(crate) fn at(self, q: Pos, [x, y]: [usize; 2], [w, h]: [usize; 2], top: bool) -> Pos {
        let p = [x as i32 * 256, y as i32 * 256];
        if top {
            return p;
        }
        let size = [w as i32 * 256, h as i32 * 256];
        let d: [i32; 2] = core::array::from_fn(|k| {
            let d = q[k] - p[k];
            if d.abs() * 2 > size[k] { d - d.signum() * size[k] } else { d }
        });
        if d[0].abs().max(d[1].abs()) > self.jump {
            return q;
        }
        core::array::from_fn(|k| (p[k] + ((d[k] * self.part as i32) >> 8)).rem_euclid(size[k]))
    }
}

/// Smooth motion: displacements past this (logical pixels) are jumps.
const JUMP: f64 = 32.0;

/// Smooth motion: how far on (1/256) a view `frac` of a frame on is (0: none).
pub fn view_part(frac: f64) -> u32 {
    (frac * 256.0).round().clamp(0.0, 255.0) as u32
}

/// `v` in 1/256, rounded (halves up). Without `round`/`floor`, which are library
/// calls on baseline x86-64: offset to positive, then truncated.
#[inline(always)]
pub(crate) fn fix(v: f64) -> i32 {
    const OFF: f64 = (1u64 << 31) as f64;
    ((v * 256.0 + 0.5 + OFF) as i64 - (1i64 << 31)) as i32
}

/// `t` (0 to 1) of the way from `a` to `b`, `t` in 1/65536 (0 to 65536), in two
/// halves so 32 bits hold every product: `a + (d·t_hi + (d·t_lo >> 8)) >> 8`.
#[inline(always)]
pub(crate) fn mix(a: i32, b: i32, t: u32) -> i32 {
    let d = b - a;
    a + ((d * (t >> 8) as i32 + ((d * (t & 255) as i32) >> 8)) >> 8)
}

/// The pixels round a position `p` (1/256) in a picture `n` wide (or high): the
/// first, the second (the edge repeats) and the weight of the second (0–255),
/// `p` kept on the picture.
#[inline(always)]
pub(crate) fn cell(p: i32, n: usize) -> (usize, usize, u32) {
    let p = p.clamp(0, (n as i32 - 1) * 256);
    let i = (p >> 8) as usize;
    (i, (i + 1).min(n - 1), (p & 255) as u32)
}

/// Bilinear between `a b` (top) and `c d` (bottom), values up to 65280, weights in
/// 1/256; rounded. Every product fits 32 bits.
#[inline(always)]
pub(crate) fn bilerp(a: u32, b: u32, c: u32, d: u32, fx: u32, fy: u32) -> u32 {
    let top = a * (256 - fx) + b * fx;
    let bot = c * (256 - fx) + d * fx;
    (top * (256 - fy) + bot * fy + 32768) >> 16
}

/// How many threads to split `h` rows over: up to 12, at least 32 rows each; one
/// where there are none (wasm). `WMPVIS_THREADS` caps it (1 to time the
/// single-threaded browser build natively).
pub(crate) fn threads(h: usize) -> usize {
    #[cfg(not(target_arch = "wasm32"))]
    {
        static CAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let cap = *CAP.get_or_init(|| {
            let env = std::env::var("WMPVIS_THREADS").ok().and_then(|v| v.parse().ok());
            env.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()).min(12))
        });
        cap.min(h / 32).max(1)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = h;
        1
    }
}

/// Runs `f(first_row, band)` over bands of `buf`'s rows (`w` long) on
/// [`threads`] threads.
pub(crate) fn par_bands<T: Send>(buf: &mut [T], w: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    par_bands_of(buf, w, 32, f)
}

/// [`par_bands`] for work heavy enough per row to split it `min_rows` rows a thread.
pub(crate) fn par_bands_of<T: Send>(buf: &mut [T], w: usize, min_rows: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    let h = buf.len() / w.max(1);
    let n = threads(h * 32 / min_rows.max(1));
    if n <= 1 {
        return f(0, buf);
    }
    let per = h.div_ceil(n);
    std::thread::scope(|s| {
        for (k, band) in buf.chunks_mut(per * w).enumerate() {
            let f = &f;
            s.spawn(move || f(k * per, band));
        }
    });
}

/// Indexed pixels (`w` wide) through `lut` into `out`, rows on threads; `flip` reads
/// them bottom-up; `fill` paints every pixel that colour instead.
pub(crate) fn present_indexed(src: &[u8], w: usize, flip: bool, lut: &[u32; 256], fill: Option<u32>, out: &mut [u32]) {
    let h = out.len() / w.max(1);
    par_bands(out, w, |y0, band| {
        for (k, row) in band.chunks_mut(w).enumerate() {
            let y = y0 + k;
            let sy = if flip { h - 1 - y } else { y };
            match fill {
                Some(c) => row.fill(c),
                None => {
                    for (d, &s) in row.iter_mut().zip(&src[sy * w..][..w]) {
                        *d = lut[s as usize];
                    }
                }
            }
        }
    });
}

/// What truncating `v` towards zero gives on average over its fraction: `v` moved
/// half a pixel towards zero, and nothing within half a pixel of it. Where the
/// original truncates a position this keeps its drift (half the motion of some
/// movements) without its steps.
pub(crate) fn trunc_mean(v: f64) -> f64 {
    v.signum() * (v.abs() - 0.5).max(0.0)
}

/// The blur's 1-D kernel: a sampled Gaussian whose variance is `var` native pixels²,
/// its weights summing to 1.
pub(crate) fn kernel(var: f64) -> Vec<f32> {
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

/// [`kernel`] in whole 1/4096ths: each weight rounded, the centre taking what makes
/// the sum exactly 4096 (so a flat field stays flat), symmetric.
pub(crate) fn kernel_fixed(var: f64) -> Vec<u32> {
    let k = kernel(var);
    let r = k.len() / 2;
    let mut q: Vec<u32> = k.iter().map(|&v| (v as f64 * 4096.0).round() as u32).collect();
    for i in 0..r {
        q[k.len() - 1 - i] = q[i];
    }
    let rest: u32 = q.iter().enumerate().filter(|&(i, _)| i != r).map(|(_, &v)| v).sum();
    q[r] = 4096 - rest;
    q
}

/// The blur at native size, and what it keeps between frames.
#[derive(Default)]
pub(crate) struct Blur {
    /// Horizontal and vertical kernels (1/4096), and the size they were made for.
    kernels: Option<(Hi, Kernel, Kernel)>,
    /// The intermediate rows, in 1/4096.
    tmp: Vec<u32>,
}

impl Blur {
    /// Each pixel of `dst` the average of `src` round it (the original's 5-pixel cross
    /// scaled by `k`: a Gaussian of variance 0.4·k² per axis), rounded down as its
    /// `sum / 5` is on average, then through `ring`. The edges wrap round (`wrap`,
    /// as Battery's do) or repeat.
    pub fn run(&mut self, hi: Hi, src: &[u8], dst: &mut [u8], ring: &[u8; 0x500], wrap: bool) {
        let _t = crate::profile::span("blur (hires)");
        let (kh, kv) = self.kernels(hi);
        let (w, h) = (hi.nw as usize, hi.nh as usize);
        self.tmp.resize(w * h, 0);
        let edge = move |i: isize, n: usize| {
            if wrap { i.rem_euclid(n as isize) as usize } else { i.clamp(0, n as isize - 1) as usize }
        };
        // Across, a tap at a time over the whole row (row bands on threads: each row
        // is its own, so the result does not depend on the split).
        let rh = kh.len() / 2;
        par_bands(&mut self.tmp, w, |y0, band| {
            let mut row = vec![0u32; w + 2 * rh];
            for (k, t) in band.chunks_mut(w).enumerate() {
                let s = &src[(y0 + k) * w..][..w];
                for (r, &v) in row[rh..rh + w].iter_mut().zip(s) {
                    *r = v as u32;
                }
                for i in 0..rh {
                    row[i] = s[edge(i as isize - rh as isize, w)] as u32;
                    row[rh + w + i] = s[edge((w + i) as isize, w)] as u32;
                }
                t.fill(0);
                for (j, &k) in kh.iter().enumerate() {
                    for (a, &v) in t.iter_mut().zip(&row[j..][..w]) {
                        *a += k * v;
                    }
                }
            }
        });
        // Down, in 1/4096² (at most 255·2²⁴ plus the bias: 32 bits hold it); the
        // index is the sum plus 0.1, rounded down.
        let rv = kv.len() / 2;
        let tmp = &self.tmp;
        par_bands(dst, w, |y0, band| {
            let mut acc = vec![0u32; w];
            for (k, d) in band.chunks_mut(w).enumerate() {
                let y = y0 + k;
                acc.fill(1_677_722); // 0.1 · 2²⁴
                for (j, &k) in kv.iter().enumerate() {
                    let yy = edge(y as isize + j as isize - rv as isize, h);
                    for (a, &t) in acc.iter_mut().zip(&tmp[yy * w..][..w]) {
                        *a += k * t;
                    }
                }
                for (d, &a) in d.iter_mut().zip(&acc) {
                    *d = ring[((a >> 24) as usize).min(255) * 5];
                }
            }
        });
    }
}

impl Blur {
    /// The kernels for `hi`, across and down.
    fn kernels(&mut self, hi: Hi) -> (Kernel, Kernel) {
        if self.kernels.as_ref().is_none_or(|(k, _, _)| *k != hi) {
            let k = |k: f64| Arc::new(kernel_fixed(0.4 * k * k));
            self.kernels = Some((hi, k(hi.kx), k(hi.ky)));
        }
        let (_, kh, kv) = self.kernels.as_ref().expect("made");
        (kh.clone(), kv.clone())
    }

    /// [`run`](Self::run), recorded.
    pub fn pass(&mut self, hi: Hi, ring: &[u8; 0x500], wrap: bool) -> Pass {
        let (kh, kv) = self.kernels(hi);
        Pass::Blur { kh, kv, ring: Box::new(core::array::from_fn(|i| ring[i * 5])), wrap }
    }
}

/// A movement at native size: every pixel of `dst` from its source position in
/// `src`, between pixels; during a transition, `t` (1/65536) of the way from the old
/// map's position to the new one's.
pub(crate) fn remap(hi: Hi, src: &[u8], dst: &mut [u8], map: &[Pos], old: Option<(&[Pos], u32)>, flow: Option<Flow>) {
    let _t = crate::profile::span("remap");
    let (w, h) = (hi.nw as usize, hi.nh as usize);
    par_bands(dst, w, |y0, band| {
        for (k, d) in band.iter_mut().enumerate() {
            let i = y0 * w + k;
            let [mut x, mut y] = map[i];
            if let Some((o, t)) = old {
                let [ox, oy] = o[i];
                x = mix(ox, x, t);
                y = mix(oy, y, t);
            }
            if let Some(f) = flow {
                [x, y] = f.at([x, y], [i % w, i / w], [w, h], false);
            }
            let (x0, x1, fx) = cell(x, w);
            let (y0, y1, fy) = cell(y, h);
            let p = |x: usize, y: usize| src[y * w + x] as u32;
            *d = bilerp(p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1), fx, fy) as u8;
        }
    });
}

/// A native map from the original's integer map on the `w`×`h` logical surface
/// (`map[i]` the source pixel's index): each native pixel moves by the displacement
/// of the logical pixels round it, interpolated between their centres (not across
/// seams). The truncations' coherent part (whole regions moving a pixel more, which
/// shapes some movements) stays; their pixel-to-pixel noise averages out.
pub(crate) fn upsample(hi: Hi, w: i32, h: i32, map: &[i32]) -> Vec<Pos> {
    let _t = crate::profile::span("map upsample");
    let d: Vec<[f32; 2]> = map
        .iter()
        .enumerate()
        .map(|(i, &m)| {
            let (x, y) = (i as i32 % w, i as i32 / w);
            [(m % w - x) as f32, (m / w - y) as f32]
        })
        .collect();
    let at = |x: usize, y: usize| d[y * w as usize + x];
    let cell = |p: f64, n: i32| {
        let p = p.clamp(0.0, (n - 1) as f64);
        let i = (p as usize).min(n as usize - 1);
        (i, (i + 1).min(n as usize - 1), (p - i as f64) as f32)
    };
    let mut out = vec![[0; 2]; (hi.nw * hi.nh) as usize];
    par_bands(&mut out, hi.nw as usize, |r0, band| {
        for (k, row) in band.chunks_mut(hi.nw as usize).enumerate() {
            let ny = (r0 + k) as i32;
            let y = hi.ly(ny);
            let (y0, y1, fy) = cell(y, h);
            for nx in 0..hi.nw {
                let x = hi.lx(nx);
                let (x0, x1, fx) = cell(x, w);
                let q = [at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1)];
                let spread = |c: usize| {
                    let (lo, hi) = q.iter().fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v[c]), h.max(v[c])));
                    hi - lo
                };
                let [dx, dy] = if spread(0).max(spread(1)) > 1.5 {
                    // A seam (a map's edge, the identity's border): no blending across it.
                    q[(fx >= 0.5) as usize + 2 * (fy >= 0.5) as usize]
                } else {
                    let lerp = |a: [f32; 2], b: [f32; 2], t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                    lerp(lerp(q[0], q[1], fx), lerp(q[2], q[3], fx), fy)
                };
                row[nx as usize] = hi.native(x + dx as f64, y + dy as f64);
            }
        }
    });
    out
}

/// A native picture: its pixels, or (on the GPU) what is done to them recorded.
pub(crate) enum Target<'a> {
    Px(&'a mut [u8]),
    Rec(&'a mut Recorder),
}

/// A [`Target`] to draw on.
pub(crate) enum Ink<'a> {
    Px(Bytes<'a>),
    Rec(Rec<'a>),
}

impl Canvas for Ink<'_> {
    fn size(&self) -> (i32, i32) {
        match self {
            Ink::Px(b) => b.size(),
            Ink::Rec(r) => r.size(),
        }
    }

    #[inline]
    fn blend(&mut self, x: i32, y: i32, c: u32, a: f32) {
        match self {
            Ink::Px(b) => b.blend(x, y, c, a),
            Ink::Rec(r) => r.blend(x, y, c, a),
        }
    }
}

/// Drawing on a native picture in logical coordinates, `w`×`h` logical pixels.
pub(crate) struct Pen<'a> {
    pub hi: Hi,
    pub w: i32,
    pub h: i32,
    pub px: Target<'a>,
}

impl Pen<'_> {
    pub fn bytes(&mut self) -> Ink<'_> {
        let (w, h) = (self.hi.nw, self.hi.nh);
        match &mut self.px {
            Target::Px(px) => Ink::Px(Bytes { w, h, px }),
            Target::Rec(rec) => Ink::Rec(Rec { w, h, rec }),
        }
    }

    /// Draws `s` now, or records it.
    fn shape(&mut self, s: Shape) {
        let (w, h) = (self.hi.nw, self.hi.nh);
        match &mut self.px {
            Target::Px(px) => s.draw(&mut Bytes { w, h, px }),
            Target::Rec(rec) => rec.shape(s),
        }
    }

    /// A point the original truncates to a pixel, in native coordinates.
    fn point(&self, x: f64, y: f64) -> (f64, f64) {
        (x * self.hi.kx, y * self.hi.ky)
    }

    /// Pixel `(x, y)`'s whole square.
    pub fn cell(&mut self, x: i32, y: i32, c: u8) {
        let hi = self.hi;
        let (x0, y0) = (x as f64 * hi.kx, y as f64 * hi.ky);
        self.shape(Shape::Rect { x0, y0, x1: x0 + hi.kx, y1: y0 + hi.ky, c });
    }

    /// A dot at a point, as large as a logical pixel (in area).
    pub fn dot(&mut self, x: f64, y: f64, c: u8) {
        let (px, py) = self.point(x, y);
        let d = self.hi.k() * core::f64::consts::FRAC_2_SQRT_PI; // √(4/π)
        self.shape(Shape::Disc { cx: px, cy: py, diameter: d, c });
    }

    /// A line between points, `k` wide; with `clamp` the ends are kept on the
    /// surface first (as a clamped line's are kept on the edge pixels).
    pub fn line(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c: u8, clamp: bool) {
        let (w, h) = (self.w as f64, self.h as f64);
        let cx = |x: f64| if clamp { x.clamp(0.5, w - 0.5) } else { x };
        let cy = |y: f64| if clamp { y.clamp(0.5, h - 0.5) } else { y };
        let (ax, ay) = self.point(cx(x0), cy(y0));
        let (bx, by) = self.point(cx(x1), cy(y1));
        let k = self.hi.k();
        self.shape(Shape::Line { x0: ax, y0: ay, x1: bx, y1: by, width: k, c });
    }

    /// A line between pixel indices (their centres).
    pub fn line_px(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u8) {
        let p = |v: i32| v as f64 + 0.5;
        self.line(p(x0), p(y0), p(x1), p(y1), c, false);
    }

    /// Edge strips one logical pixel wide: top and bottom (`rows`), left and right
    /// (`cols`).
    pub fn edges(&mut self, rows: bool, cols: bool, c: u8) {
        let hi = self.hi;
        let (w, h) = (hi.nw as f64, hi.nh as f64);
        let mut rect = |x0, y0, x1, y1| self.shape(Shape::Rect { x0, y0, x1, y1, c });
        if rows {
            rect(0.0, 0.0, w, hi.ky);
            rect(0.0, h - hi.ky, w, h);
        }
        if cols {
            rect(0.0, 0.0, hi.kx, h);
            rect(w - hi.kx, 0.0, w, h);
        }
    }

    /// The edge strips mapped through `lut`.
    pub fn edges_lut(&mut self, lut: &[u8; 256]) {
        let hi = self.hi;
        let (w, h) = (hi.nw as usize, hi.nh as usize);
        let (rows, cols) = ((hi.ky.round() as usize).clamp(1, h), (hi.kx.round() as usize).clamp(1, w));
        let px = match &mut self.px {
            Target::Px(px) => px,
            Target::Rec(rec) => {
                return rec.pass(Pass::Lut { lut: Box::new(*lut), rows: rows as u32, cols: cols as u32 });
            }
        };
        for y in 0..h {
            let row = &mut px[y * w..][..w];
            if y < rows || y >= h - rows {
                row.iter_mut().for_each(|p| *p = lut[*p as usize]);
            } else {
                for x in (0..cols).chain(w - cols..w) {
                    row[x] = lut[row[x] as usize];
                }
            }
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
        assert_eq!((w, h), (384, 424));
        let (w, h, _) = Hi::fit(1920, 1080, (256, 192));
        assert_eq!((w, h), (342, 192));
        let (w, h, _) = Hi::fit(2, 300, (384, 288));
        assert_eq!((w, h), (384, 1152));
    }

    #[test]
    fn fixed_kernel_sums_to_one() {
        for var in [0.4, 1.6, 6.4, 14.4, 40.0] {
            let k = kernel_fixed(var);
            assert_eq!(k.iter().sum::<u32>(), 4096);
            assert!(k.iter().zip(k.iter().rev()).all(|(a, b)| a == b));
        }
    }

    #[test]
    fn mix_and_bilerp_stay_in_range() {
        assert_eq!(mix(-1000, 3000, 0), -1000);
        assert_eq!(mix(-1000, 3000, 65536), 3000);
        assert_eq!(mix(0, 4096, 32768), 2048);
        let big = 3840 * 256;
        assert_eq!(mix(-big, big, 65536), big);
        assert_eq!(bilerp(65280, 65280, 65280, 65280, 255, 255), 65280);
        assert_eq!(bilerp(0, 255, 0, 255, 128, 77), 128);
    }

    #[test]
    fn blur_keeps_a_flat_field() {
        let hi = Hi::fit(64, 48, (32, 24)).2;
        let ring: [u8; 0x500] = core::array::from_fn(|s| (s / 5) as u8);
        let src = vec![100u8; 64 * 48];
        let mut dst = vec![0u8; 64 * 48];
        for wrap in [true, false] {
            Blur::default().run(hi, &src, &mut dst, &ring, wrap);
            assert!(dst.iter().all(|&v| v == 100), "wrap {wrap}");
        }
    }
}
