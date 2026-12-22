//! Plenoptic's enhanced mode: the canvas at the window's native size (see
//! `wmp::hires` for the logical/native scheme), in floating point.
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
use crate::wmp::hires::{Hi, kernel, par_bands};
use crate::x87::{fcos, fsin, ftol};

/// A pixel: the DIB's bytes (blue, green, red, alpha) as floats.
pub(super) type Px = [f32; 4];

fn lanes(c: u32) -> Px {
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

/// One axis of the blur: a sampled kernel when it is narrow, else three box passes
/// of nearly the same variance (constant cost at any size).
enum Kind {
    Kernel(Vec<f32>),
    Boxes([usize; 3]),
}

impl Kind {
    fn new(var: f64) -> Self {
        if var < 9.0 {
            return Kind::Kernel(kernel(var));
        }
        // The three odd box widths, at most 4 apart, whose variances, (w² − 1)/12, sum
        // closest to `var`.
        let v = |w: usize| ((w * w) as f64 - 1.0) / 12.0;
        let top = (12.0 * var + 1.0).sqrt() as usize | 1;
        let mut best = ([1; 3], f64::MAX);
        for a in (1..=top).step_by(2) {
            for b in (a..=top).step_by(2) {
                // Near-equal widths: the sum of very unequal boxes is no Gaussian.
                for c in (b..=top.min(a + 4)).step_by(2) {
                    let e = (v(a) + v(b) + v(c) - var).abs();
                    if e < best.1 {
                        best = ([a, b, c], e);
                    }
                }
            }
        }
        Kind::Boxes(best.0)
    }
}

/// A vertical stage: rows in (index `i`, outside the picture zero), each output row
/// `j` the weighted sum of inputs `j − r ..= j + r`, out once input `j + r` is in.
struct Stage {
    /// Weights, or `None` for a box (a running sum).
    weights: Option<Vec<f32>>,
    n: usize,
    ring: Vec<Vec<Px>>,
    acc: Vec<Px>,
    out: Vec<Px>,
}

impl Stage {
    fn new(weights: Option<Vec<f32>>, n: usize) -> Self {
        Self { weights, n, ring: Vec::new(), acc: Vec::new(), out: Vec::new() }
    }

    fn reach(&self) -> usize {
        self.n / 2
    }

    fn reset(&mut self, w: usize) {
        self.ring.resize(self.n, Vec::new());
        for r in &mut self.ring {
            r.clear();
            r.resize(w, [0.0; 4]);
        }
        self.acc.clear();
        self.acc.resize(w, [0.0; 4]);
        self.out.resize(w, [0.0; 4]);
    }

    /// Takes input row `i`; true when output row `i − reach` is in `out`.
    fn take(&mut self, i: usize, h: usize, row: Option<&[Px]>) -> bool {
        let slot = i % self.n;
        match &self.weights {
            None => {
                let old = &mut self.ring[slot];
                let inv = 1.0 / self.n as f32;
                let row = row.unwrap_or(&[]);
                let zero = [0.0f32; 4];
                let w = self.acc.len();
                for x in 0..w {
                    let r = if row.is_empty() { zero } else { row[x] };
                    let (a, o) = (&mut self.acc[x], &mut old[x]);
                    let mut v = [0.0f32; 4];
                    for c in 0..4 {
                        a[c] += r[c] - o[c];
                        v[c] = a[c] * inv;
                    }
                    *o = r;
                    self.out[x] = v;
                }
            }
            Some(k) => {
                match row {
                    Some(row) => self.ring[slot].copy_from_slice(row),
                    None => self.ring[slot].fill([0.0; 4]),
                }
                self.out.fill([0.0; 4]);
                // Input i − n + 1 + t, for t in 0..n (rows before 0 are still zero).
                for (t, &kw) in k.iter().enumerate() {
                    let src = &self.ring[(i + 1 + t) % self.n];
                    for (o, s) in self.out.iter_mut().zip(src) {
                        for c in 0..4 {
                            o[c] += kw * s[c];
                        }
                    }
                }
            }
        }
        (self.reach()..self.reach() + h).contains(&i)
    }
}

/// Feeds input row `i` to stage `s` and on down the chain; the output row index if
/// the last stage gave one.
fn push(st: &mut [Stage], s: usize, i: usize, h: usize, row: Option<&[Px]>) -> Option<usize> {
    let (head, tail) = st.split_at_mut(s + 1);
    let cur = &mut head[s];
    if !cur.take(i, h, row) {
        return None;
    }
    let j = i - cur.reach();
    if tail.is_empty() {
        return Some(j);
    }
    let out = std::mem::take(&mut cur.out);
    let r = push(tail, 0, j, h, Some(&out));
    head[s].out = out;
    r
}

/// The blur along one axis.
struct Axis {
    kind: Kind,
}

impl Axis {
    fn new(var: f64) -> Self {
        Self { kind: Kind::new(var) }
    }

    /// Fresh stages to run it down rows `w` long.
    fn stages(&self, w: usize) -> Vec<Stage> {
        let mut st = match &self.kind {
            Kind::Kernel(k) => vec![Stage::new(Some(k.clone()), k.len())],
            Kind::Boxes(b) => b.iter().map(|&n| Stage::new(None, n)).collect(),
        };
        for s in &mut st {
            s.reset(w);
        }
        st
    }
}

fn row_kernel(src: &[Px], dst: &mut [Px], k: &[f32]) {
    let r = (k.len() / 2) as isize;
    let n = src.len() as isize;
    for (x, d) in dst.iter_mut().enumerate() {
        let mut acc = [0.0f32; 4];
        for (j, &kw) in k.iter().enumerate() {
            let sx = x as isize + j as isize - r;
            if (0..n).contains(&sx) {
                let s = src[sx as usize];
                for c in 0..4 {
                    acc[c] += kw * s[c];
                }
            }
        }
        *d = acc;
    }
}

fn row_box(src: &[Px], dst: &mut [Px], width: usize) {
    let r = width / 2;
    let n = src.len();
    let inv = 1.0 / width as f32;
    let mut acc = [0.0f32; 4];
    for s in &src[..r.min(n)] {
        for c in 0..4 {
            acc[c] += s[c];
        }
    }
    for x in 0..n {
        if x + r < n {
            for c in 0..4 {
                acc[c] += src[x + r][c];
            }
        }
        if x > r {
            for c in 0..4 {
                acc[c] -= src[x - r - 1][c];
            }
        }
        dst[x] = acc.map(|v| v * inv);
    }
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
    /// The blur's axes, copying and in place.
    passes: [(Axis, Axis); 2],
}

impl HiCanvas {
    pub fn new(hi: Hi, lw: i32, lh: i32) -> Self {
        let n = (hi.nw * hi.nh) as usize;
        let k2 = |v: f64| (Axis::new(v * hi.kx * hi.kx), Axis::new(v * hi.ky * hi.ky));
        Self { hi, lw, lh, t: vec![[0.0; 4]; n], c: Vec::new(), s1: vec![[0.0; 4]; n], passes: [k2(0.5), k2(1.0)] }
    }

    /// The reference box's corner on the logical surface (it is centred).
    fn origin(&self) -> (f64, f64) {
        ((self.lw - self.hi.rw) as f64 * 0.5, (self.lh - self.hi.rh) as f64 * 0.5)
    }

    /// 0x4b8cf117 scaled: the main canvas blurred into the layer canvas
    /// (`in_place` false) or into itself, each channel less the pass's loss.
    ///
    /// Across, row by row; then down, in bands of rows: each band's rows flow
    /// through the vertical stages (each keeping a ring of the rows it spans),
    /// starting as far above the band as the stages reach.
    pub fn blur(&mut self, fade: u8, in_place: bool) {
        let (w, h) = (self.hi.nw as usize, self.hi.nh as usize);
        let loss = if in_place { 2.0 * fade as f32 + 0.75 } else { fade as f32 + 0.375 };
        if !in_place && self.c.len() != w * h {
            self.c = vec![[0.0; 4]; w * h];
        }
        let (across, down) = &self.passes[in_place as usize];
        let src = &self.t;
        par_bands(&mut self.s1, w, |y0, band| {
            let mut tmp = vec![[0.0f32; 4]; w];
            for (r, row) in band.chunks_mut(w).enumerate() {
                let src = &src[(y0 + r) * w..][..w];
                match &across.kind {
                    Kind::Kernel(k) => row_kernel(src, row, k),
                    Kind::Boxes(b) => {
                        row_box(src, row, b[0]);
                        row_box(row, &mut tmp, b[1]);
                        row_box(&tmp, row, b[2]);
                    }
                }
            }
        });
        let s1 = &self.s1;
        let dst = if in_place { &mut self.t } else { &mut self.c };
        par_bands(dst, w, |y0, band| {
            let y1 = y0 + band.len() / w;
            let mut st = down.stages(w);
            let reach: usize = st.iter().map(Stage::reach).sum();
            let mut emit = |j: Option<usize>, st: &[Stage]| {
                if let Some(j) = j.filter(|j| (y0..y1).contains(j)) {
                    let out = &st[st.len() - 1].out;
                    for (d, o) in band[(j - y0) * w..][..w].iter_mut().zip(out) {
                        *d = o.map(|v| (v - loss).max(0.0));
                    }
                }
            };
            for i in y0.saturating_sub(reach)..h.min(y1 + reach) {
                let j = push(&mut st, 0, i, h, Some(&s1[i * w..][..w]));
                emit(j, &st);
            }
            if y1 + reach > h {
                for s in 0..st.len() {
                    for i in h..h + st[s].reach() {
                        let j = push(&mut st, s, i, h, None);
                        emit(j, &st);
                    }
                }
            }
        });
    }

    /// 0x4b8cefa5 between pixels: the layer canvas magnified by `zoom` about the
    /// centre into the main canvas.
    pub fn zoom(&mut self, zoom: f64) {
        let (w, h) = (self.hi.nw as usize, self.hi.nh as usize);
        let [cx, cy] = self.hi.native((self.lw / 2) as f64, (self.lh / 2) as f64);
        let (cx, cy, inv) = (cx as f64, cy as f64, 1.0 / zoom);
        let src = &self.c;
        let xs: Vec<(usize, usize, f32)> = (0..w)
            .map(|x| {
                let s = (cx + (x as f64 - cx) * inv).clamp(0.0, (w - 1) as f64);
                let i = (s as usize).min(w - 1);
                (i, (i + 1).min(w - 1), (s - i as f64) as f32)
            })
            .collect();
        par_bands(&mut self.t, w, |y0, band| {
            for (r, row) in band.chunks_mut(w).enumerate() {
                let s = (cy + ((y0 + r) as f64 - cy) * inv).clamp(0.0, (h - 1) as f64);
                let i = (s as usize).min(h - 1);
                let (r0, r1, fy) = (&src[i * w..][..w], &src[(i + 1).min(h - 1) * w..][..w], (s - i as f64) as f32);
                for (d, &(x0, x1, fx)) in row.iter_mut().zip(&xs) {
                    for c in 0..4 {
                        let top = r0[x0][c] + (r0[x1][c] - r0[x0][c]) * fx;
                        let bot = r1[x0][c] + (r1[x1][c] - r1[x0][c]) * fx;
                        d[c] = top + (bot - top) * fy;
                    }
                }
            }
        });
    }

    /// The anti-aliased polyline through `pts` (logical points) onto the layer
    /// canvas, each pixel once by its largest coverage (gathered in the unused alpha
    /// lane). Bands of rows run in parallel, each drawing its part of every segment.
    fn polyline(&mut self, pts: &[(f64, f64)], c: u32, op: Op) {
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
                let o = y0 as f64;
                raster::segment_pixels((w as i32, bh as i32), (x0, sy0 - o, x1, sy1 - o), k, |x, y, a| {
                    let i = y as usize * w + x as usize;
                    let p = &mut band[i][3];
                    if *p == 0.0 {
                        touched.push(i);
                    }
                    *p = p.max(a);
                });
            }
            for i in touched {
                let p = &mut band[i];
                let a = std::mem::take(&mut p[3]);
                for k in 0..3 {
                    p[k] = match op {
                        Op::Add(n) => (p[k] + a * n * c[k]).min(255.0),
                        Op::Average(s) => p[k] + a * s * (c[k] - p[k]),
                    };
                }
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
                    let p = &mut band[(ny as usize - b0) * w + nx as usize];
                    for c in 0..3 {
                        let col = c0[c] + (c1[c] - c0[c]) * t;
                        p[c] += cov * (col - p[c]);
                    }
                }
            }
        });
    }

    /// The particles' sprites: an orange cone `rw / 32` across at each, a grey one
    /// at its reflection, added tinted (0x4b8cf528, mode Add).
    pub fn particles(&mut self, p: &Particles) {
        let hi = self.hi;
        let (ox, oy) = self.origin();
        let (rw, rh) = (hi.rw as f64, hi.rh as f64);
        let size = (hi.rw / 32) as f64;
        let rad = (hi.rw / 32 / 2) as f64;
        let w = hi.nw as usize;
        // The corner is truncated; the cone's centre is the pixel half the size in,
        // at `corner + size/2` on average.
        let sprites: Vec<(f64, f64, Px, bool)> = (0..p.len())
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
                        let d = &mut band[(ny as usize - b0) * w + nx as usize];
                        for c in 0..3 {
                            d[c] = (d[c] + tint[c] * s[c] * (1.0 / 256.0)).min(255.0);
                        }
                    }
                }
            }
        });
    }

    /// The black frame (0x4b8d1255): the outermost logical pixel all round.
    pub fn frame(&mut self) {
        let hi = self.hi;
        let w = hi.nw as usize;
        // How much of native pixel n lies in the first or last logical pixel.
        let edge = |n: i32, size: i32, k: f64| {
            let (a, b) = (n as f64, n as f64 + 1.0);
            let near = (k.min(b) - a).clamp(0.0, 1.0);
            let far = (b - (size as f64 - k).max(a)).clamp(0.0, 1.0);
            near.max(far) as f32
        };
        let bx = hi.kx.ceil() as i32;
        for ny in 0..hi.nh {
            let ey = edge(ny, hi.nh, hi.ky);
            let mut dim = |nx: i32| {
                let e = ey.max(edge(nx, hi.nw, hi.kx));
                let p = &mut self.t[ny as usize * w + nx as usize];
                *p = p.map(|v| v * (1.0 - e));
            };
            if ey > 0.0 {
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
    /// from the edges).
    #[test]
    fn blur_spreads_by_the_variance() {
        for (nw, nh) in [(300, 220), (1920, 1080)] {
            let (lw, lh, hi) = Hi::fit(nw, nh, (256, 192));
            for in_place in [false, true] {
                let mut h = HiCanvas::new(hi, lw, lh);
                let (cx, cy) = (nw as usize / 2, nh as usize / 2);
                h.t[cy * nw as usize + cx] = [1e6; 4];
                h.blur(0, in_place);
                h.blur(0, in_place);
                let out = if in_place { &h.t } else { &h.c };
                let (mut m, mut vx, mut vy) = (0.0, 0.0, 0.0);
                for (i, p) in out.iter().enumerate() {
                    let v = p[0] as f64;
                    let (x, y) = ((i % nw as usize) as f64 - cx as f64, (i / nw as usize) as f64 - cy as f64);
                    m += v;
                    vx += v * x * x;
                    vy += v * y * y;
                }
                let want = if in_place { 1.0 } else { 0.5 };
                // One pass of `h.blur` only (the second ran on the copy's source).
                let passes = if in_place { 2.0 } else { 1.0 };
                // Less the loss per pixel the point has reached.
                assert!((m / 1e6 - 1.0).abs() < 0.005, "{nw} in place {in_place}: mass {m}");
                assert!((vx / m / (want * passes * hi.kx * hi.kx) - 1.0).abs() < 0.05, "{nw}: x {}", vx / m);
                assert!((vy / m / (want * passes * hi.ky * hi.ky) - 1.0).abs() < 0.05, "{nw}: y {}", vy / m);
            }
        }
    }

    #[test]
    fn boxes_match_the_variance() {
        for var in [9.0, 9.7, 15.7, 31.4, 100.0] {
            let Kind::Boxes(b) = Kind::new(var) else { panic!() };
            assert!(b[2] - b[0] <= 4);
            let v: f64 = b.iter().map(|&w| ((w * w) as f64 - 1.0) / 12.0).sum();
            assert!((v - var).abs() / var < 0.05, "{var}: {b:?} gives {v}");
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
