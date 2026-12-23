//! A blur for floating-point colour pictures at native size (enhanced Plenoptic and
//! Alchemy): a separable Gaussian of a given variance per axis, a sampled kernel
//! when narrow, else three box passes of nearly the same variance (constant cost
//! at any size). Across, row by row; then down, in bands of rows: each band's rows
//! flow through the vertical stages (each keeping a ring of the rows it spans),
//! starting as far above the band as the stages reach. Both run on several
//! threads ([`par_bands`]). Outside the picture is black, or the picture wrapped round.

use crate::wmp::hires::{kernel, par_bands};

/// A pixel: the DIB's bytes (blue, green, red, alpha) as floats.
pub(crate) type Px = [f32; 4];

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
                // Input i − n + 1 + t, for t in 0..n (rows before 0 are still zero); the
                // kernel is symmetric, so rows `r ± t` share a weight.
                let r = self.n / 2;
                let row = |t: usize| &self.ring[(i + 1 + t) % self.n][..];
                let mid = row(r);
                for (x, o) in self.out.iter_mut().enumerate() {
                    *o = mid[x].map(|v| v * k[r]);
                }
                // Two pairs of rows at a time: fewer passes over the output.
                let mut t = 1;
                while t <= r {
                    let (a, b, ka) = (row(r - t), row(r + t), k[r + t]);
                    if t < r {
                        let (c2, d2, kb) = (row(r - t - 1), row(r + t + 1), k[r + t + 1]);
                        for (x, o) in self.out.iter_mut().enumerate() {
                            for c in 0..4 {
                                o[c] += ka * (a[x][c] + b[x][c]) + kb * (c2[x][c] + d2[x][c]);
                            }
                        }
                        t += 2;
                    } else {
                        for (x, o) in self.out.iter_mut().enumerate() {
                            for c in 0..4 {
                                o[c] += ka * (a[x][c] + b[x][c]);
                            }
                        }
                        t += 1;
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

/// `src` padded with `r` pixels at each end: black, or the row wrapped round.
fn pad(src: &[Px], r: usize, wrap: bool, out: &mut Vec<Px>) {
    let n = src.len();
    out.clear();
    let at = |x: isize| -> Px {
        if wrap {
            src[x.rem_euclid(n as isize) as usize]
        } else if (0..n as isize).contains(&x) {
            src[x as usize]
        } else {
            [0.0; 4]
        }
    };
    out.extend((-(r as isize)..0).map(at));
    out.extend_from_slice(src);
    out.extend((n as isize..(n + r) as isize).map(at));
}

/// The kernel is symmetric: the taps at `±t` share their weight.
fn row_kernel(src: &[Px], dst: &mut [Px], k: &[f32], wrap: bool, buf: &mut Vec<Px>) {
    let r = k.len() / 2;
    pad(src, r, wrap, buf);
    for (x, d) in dst.iter_mut().enumerate() {
        let win = &buf[x..x + k.len()];
        let mut acc = win[r].map(|v| v * k[r]);
        for t in 1..=r {
            let (a, b, kw) = (win[r - t], win[r + t], k[r + t]);
            for c in 0..4 {
                acc[c] += kw * (a[c] + b[c]);
            }
        }
        *d = acc;
    }
}

fn row_box(src: &[Px], dst: &mut [Px], width: usize, wrap: bool, buf: &mut Vec<Px>) {
    let r = width / 2;
    let inv = 1.0 / width as f32;
    // `buf[x + r]` is pixel `x`; the window for output `x` is `buf[x ..= x + 2r]`.
    pad(src, r + 1, wrap, buf);
    let buf = &buf[1..];
    let mut acc = [0.0f32; 4];
    for s in &buf[..2 * r] {
        for c in 0..4 {
            acc[c] += s[c];
        }
    }
    for (x, d) in dst.iter_mut().enumerate() {
        let (a, b) = (buf[x + 2 * r], if x > 0 { buf[x - 1] } else { [0.0; 4] });
        for c in 0..4 {
            acc[c] += a[c] - b[c];
        }
        *d = acc.map(|v| v * inv);
    }
}

/// What happens to each channel after the blur.
#[derive(Clone, Copy)]
pub(crate) enum Finish {
    /// Less a fixed amount (an average rounding loss and a fade), floored at 0.
    Loss(f32),
    /// Rounded down to a whole level, as the original's integer sums are: flat
    /// areas keep their level, gradients and detail lose some each pass.
    Floor,
}

/// The blur for one pair of variances (native pixels², across and down).
pub(crate) struct FBlur {
    across: Axis,
    down: Axis,
    /// Outside the picture: black, or the picture wrapped round (both axes).
    wrap: bool,
}

impl FBlur {
    pub fn new(var_x: f64, var_y: f64, wrap: bool) -> Self {
        Self { across: Axis::new(var_x), down: Axis::new(var_y), wrap }
    }

    /// `src` blurred across into `s1`; rows `w` long.
    pub fn across(&self, src: &[Px], s1: &mut [Px], w: usize) {
        let _t = crate::profile::span("fblur across");
        let (kind, wrap) = (&self.across.kind, self.wrap);
        par_bands(s1, w, |y0, band| {
            let (mut tmp, mut buf) = (vec![[0.0f32; 4]; w], Vec::new());
            for (r, row) in band.chunks_mut(w).enumerate() {
                let src = &src[(y0 + r) * w..][..w];
                match kind {
                    Kind::Kernel(k) => row_kernel(src, row, k, wrap, &mut buf),
                    Kind::Boxes(b) => {
                        row_box(src, row, b[0], wrap, &mut buf);
                        row_box(row, &mut tmp, b[1], wrap, &mut buf);
                        row_box(&tmp, row, b[2], wrap, &mut buf);
                    }
                }
            }
        });
    }

    /// `s1` blurred down into `dst`, each channel finished by `finish`.
    pub fn down(&self, s1: &[Px], dst: &mut [Px], w: usize, h: usize, finish: Finish) {
        let _t = crate::profile::span("fblur down");
        let (down, wrap) = (&self.down, self.wrap);
        par_bands(dst, w, |y0, band| {
            let y1 = y0 + band.len() / w;
            let mut st = down.stages(w);
            let reach: usize = st.iter().map(Stage::reach).sum();
            let mut emit = |j: Option<usize>, st: &[Stage]| {
                if let Some(j) = j.filter(|j| (y0..y1).contains(j)) {
                    let out = &st[st.len() - 1].out;
                    for (d, o) in band[(j - y0) * w..][..w].iter_mut().zip(out) {
                        *d = match finish {
                            Finish::Loss(l) => o.map(|v| (v - l).max(0.0)),
                            Finish::Floor => o.map(|v| (v + 1e-3).floor().max(0.0)),
                        };
                    }
                }
            };
            if wrap {
                // Rows numbered from `h` (those above the top are `h − 1` down to 0),
                // the stages told the picture is three times as tall: they see no
                // edge, and the rows beyond come from the other end.
                for v in y0 + h - reach..y1 + h + reach {
                    let j = push(&mut st, 0, v, 3 * h, Some(&s1[(v % h) * w..][..w]));
                    emit(j.and_then(|j| j.checked_sub(h)), &st);
                }
                return;
            }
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
