//! A blur for colour pictures at native size (enhanced Plenoptic and Alchemy): a
//! separable Gaussian of a given variance per axis, a sampled kernel when narrow,
//! else three box passes of nearly the same variance (constant cost at any size).
//! Across, row by row; then down, in bands of rows: each band's rows flow through
//! the vertical stages (each keeping a ring of the rows it spans), starting as far
//! above the band as the stages reach. Both run on several threads ([`par_bands`]).
//! Outside the picture is black, or the picture wrapped round.
//!
//! Integer arithmetic throughout, so a GPU can repeat it exactly. Channels are in
//! 1/256 of a level ([`Px`]); kernel weights in 1/4096, summing to exactly 4096.
//! Each axis keeps unnormalised sums through its stages (a box's sum of `n`, a
//! kernel's weighted sum) and divides once at the end, rounding to the nearest
//! (exact division): a flat field stays exactly flat. Should the sums reach 2³¹
//! (box products past 32 896: very large windows) a stage divides early.

use crate::wmp::hires::{kernel_fixed, par_bands};

/// A pixel: the DIB's bytes (blue, green, red, alpha), each in 1/256 of a level
/// (0 to 65280 = 255).
pub(crate) type Px = [u16; 4];

/// A pixel's unnormalised sums.
type Acc = [u32; 4];

/// The largest value a channel holds.
const TOP: u64 = 65280;

/// A whole level in [`Px`] units.
pub(crate) const LEVEL: f32 = 256.0;

/// A pixel's channels as levels (0–255, with fractions).
#[inline(always)]
pub(crate) fn levels(p: Px) -> [f32; 4] {
    p.map(|v| v as f32 * (1.0 / LEVEL))
}

/// Levels back into a pixel: rounded to 1/256, kept within 0–255.
#[inline(always)]
pub(crate) fn px(v: [f32; 4]) -> Px {
    v.map(|v| (v * LEVEL + 0.5).clamp(0.0, TOP as f32) as u16)
}

/// Division by `n` (at most 32 896), rounded to the nearest (halves up), for sums
/// below 2³¹: exact, as integer division (a GPU's `/`) gives it. Here by a
/// multiply (32 × 32 → 64 bits, a packed instruction, so it vectorises) by `n`'s
/// reciprocal rounded up, `m = ⌈2ˢ/n⌉` with `s = 31 + ⌈log₂ n⌉`: `m < 2³²`, and
/// its excess `e = m·n − 2ˢ < n` stays below what floors away (`x·e < 2³¹·n ≤ 2ˢ`).
#[derive(Clone, Copy)]
struct Div {
    m: u32,
    s: u32,
    half: u32,
    /// The divisor.
    n: u32,
}

impl Div {
    fn new(n: u64) -> Self {
        let s = 31 + n.next_power_of_two().trailing_zeros();
        Self { m: (1u64 << s).div_ceil(n) as u32, s, half: (n / 2) as u32, n: n as u32 }
    }

    #[inline(always)]
    fn div(self, x: u32) -> u32 {
        (((x + self.half) as u64 * self.m as u64) >> self.s) as u32
    }
}

/// One axis of the blur: a sampled kernel when it is narrow, else three box passes
/// of nearly the same variance (constant cost at any size).
enum Kind {
    Kernel(Vec<u32>),
    Boxes([usize; 3]),
}

impl Kind {
    fn new(var: f64) -> Self {
        if var < 9.0 {
            return Kind::Kernel(kernel_fixed(var));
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

/// A stage of an axis: a kernel (weights) or a box (`n` wide), and the division
/// after it, if any (the last stage's, or where the sums would outgrow 32 bits).
#[derive(Clone)]
struct Op {
    weights: Option<Vec<u32>>,
    n: usize,
    div: Option<Div>,
}

/// The blur along one axis: its stages.
struct Axis {
    ops: Vec<Op>,
    /// The stages for a recording (`record::Pass::CBlur`).
    rec: crate::record::Stages,
}

impl Axis {
    fn new(var: f64) -> Self {
        let mut ops: Vec<Op> = match Kind::new(var) {
            Kind::Kernel(k) => vec![Op { n: k.len(), weights: Some(k), div: None }],
            Kind::Boxes(b) => b.iter().map(|&n| Op { weights: None, n, div: None }).collect(),
        };
        // Each stage multiplies the sums by its factor (a box's width, a kernel's
        // 4096); divide before they (and half the divisor) could reach 2³¹, and at
        // the end.
        let factor = |o: &Op| if o.weights.is_some() { 4096 } else { o.n as u64 };
        let mut scale = 1u64;
        for i in 0..ops.len() {
            let f = factor(&ops[i]);
            if TOP * scale * f + scale * f / 2 > i32::MAX as u64 {
                ops[i - 1].div = Some(Div::new(scale));
                scale = 1;
            }
            scale *= f;
        }
        let last = ops.len() - 1;
        ops[last].div = Some(Div::new(scale));
        let rec = ops
            .iter()
            .map(|o| crate::record::Stage { weights: o.weights.clone(), n: o.n as u32, div: o.div.map_or(0, |d| d.n) })
            .collect();
        Self { ops, rec: std::sync::Arc::new(rec) }
    }

    /// Fresh stages to run it down rows `w` long.
    fn stages(&self, w: usize) -> Vec<Stage> {
        self.ops.iter().map(|o| Stage::new(o.clone(), w)).collect()
    }
}

/// Divides a row by `div`, if any.
fn normalise(row: &mut [Acc], div: Option<Div>) {
    if let Some(d) = div {
        for v in row.as_flattened_mut() {
            *v = d.div(*v);
        }
    }
}

/// A vertical stage: rows in (index `i`, outside the picture zero), each output row
/// `j` the weighted sum of inputs `j − r ..= j + r`, out once input `j + r` is in.
struct Stage {
    op: Op,
    ring: Vec<Vec<Acc>>,
    acc: Vec<Acc>,
    out: Vec<Acc>,
}

impl Stage {
    fn new(op: Op, w: usize) -> Self {
        let n = op.n;
        Self { op, ring: vec![vec![[0; 4]; w]; n], acc: vec![[0; 4]; w], out: vec![[0; 4]; w] }
    }

    fn reach(&self) -> usize {
        self.op.n / 2
    }

    /// Takes input row `i`; true when output row `i − reach` is in `out`.
    fn take(&mut self, i: usize, h: usize, row: Option<&[Acc]>) -> bool {
        let n = self.op.n;
        let slot = i % n;
        match &self.op.weights {
            None => {
                let old = &mut self.ring[slot];
                match row {
                    Some(row) => {
                        for ((a, o), r) in self.acc.iter_mut().zip(old.iter_mut()).zip(row) {
                            for c in 0..4 {
                                a[c] = a[c] + r[c] - o[c];
                            }
                            *o = *r;
                        }
                    }
                    None => {
                        for (a, o) in self.acc.iter_mut().zip(old.iter_mut()) {
                            for c in 0..4 {
                                a[c] -= o[c];
                            }
                            *o = [0; 4];
                        }
                    }
                }
                self.out.copy_from_slice(&self.acc);
            }
            Some(k) => {
                match row {
                    Some(row) => self.ring[slot].copy_from_slice(row),
                    None => self.ring[slot].fill([0; 4]),
                }
                // Input i − n + 1 + t, for t in 0..n (rows before 0 are still zero); the
                // kernel is symmetric, so rows `r ± t` share a weight.
                let r = n / 2;
                let row = |t: usize| &self.ring[(i + 1 + t) % n][..];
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
        normalise(&mut self.out, self.op.div);
        (self.reach()..self.reach() + h).contains(&i)
    }
}

/// Feeds input row `i` to stage `s` and on down the chain; the output row index if
/// the last stage gave one.
fn push(st: &mut [Stage], s: usize, i: usize, h: usize, row: Option<&[Acc]>) -> Option<usize> {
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

/// `src` padded with `r` pixels at each end: black, or the row wrapped round.
fn pad<T: Copy + Default>(src: &[T], r: usize, wrap: bool, out: &mut Vec<T>) {
    let n = src.len();
    out.clear();
    let at = |x: isize| -> T {
        if wrap {
            src[x.rem_euclid(n as isize) as usize]
        } else if (0..n as isize).contains(&x) {
            src[x as usize]
        } else {
            T::default()
        }
    };
    out.extend((-(r as isize)..0).map(at));
    out.extend_from_slice(src);
    out.extend((n as isize..(n + r) as isize).map(at));
}

/// The kernel is symmetric: the taps at `±t` share their weight.
fn row_kernel(src: &[Acc], dst: &mut [Acc], k: &[u32], wrap: bool, buf: &mut Vec<Acc>) {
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

/// Each pixel the sum of the `width` round it: a running sum, in two passes so the
/// sum's chain is one add a pixel (in one pass the compiler reassociates
/// `acc + (in − out)` into `acc + in − out`, two). First each pixel's change, what
/// comes in less what leaves (wrapping: it may be negative), then the sums.
fn row_box(src: &[Acc], dst: &mut [Acc], width: usize, wrap: bool, buf: &mut Vec<Acc>) {
    let r = width / 2;
    // `buf[x + r + 1]` is pixel `x`; output `x` sums `buf[x + 1 ..= x + 2r + 1]`.
    pad(src, r + 1, wrap, buf);
    let n = dst.len();
    let d = dst.as_flattened_mut();
    for ((d, &a), &b) in d.iter_mut().zip(buf[2 * r + 1..][..n].as_flattened()).zip(buf[..n].as_flattened()) {
        *d = a.wrapping_sub(b);
    }
    let mut acc = [0u32; 4];
    for s in &buf[..=2 * r] {
        acc = add(acc, *s);
    }
    for v in dst.iter_mut() {
        acc = add(acc, *v);
        *v = acc;
    }
}

#[inline(always)]
fn add(a: Acc, b: Acc) -> Acc {
    [a[0].wrapping_add(b[0]), a[1].wrapping_add(b[1]), a[2].wrapping_add(b[2]), a[3].wrapping_add(b[3])]
}

/// Pixels widened to sums.
fn widen(src: &[Px], dst: &mut [Acc]) {
    for (d, &s) in dst.as_flattened_mut().iter_mut().zip(src.as_flattened()) {
        *d = s as u32;
    }
}

/// What happens to each channel after the blur: less a fixed amount (an average
/// rounding loss and a fade; in 1/256 of a level), floored at 0; or rounded down to
/// a whole level, as the original's integer sums are (flat areas keep their level,
/// gradients and detail lose some each pass).
pub(crate) use crate::record::Finish;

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

    /// The pass for a recording: picture `src` blurred into `dst`.
    pub fn pass(&self, src: u8, dst: u8, finish: Finish) -> crate::record::Pass {
        crate::record::Pass::CBlur {
            src,
            dst,
            across: self.across.rec.clone(),
            down: self.down.rec.clone(),
            wrap: self.wrap,
            finish,
        }
    }

    /// `src` blurred across into `s1`; rows `w` long.
    pub fn across(&self, src: &[Px], s1: &mut [Px], w: usize) {
        let _t = crate::profile::span("fblur across");
        let (ops, wrap) = (&self.across.ops, self.wrap);
        par_bands(s1, w, |y0, band| {
            let (mut a, mut b, mut buf) = (vec![[0u32; 4]; w], vec![[0u32; 4]; w], Vec::new());
            for (r, row) in band.chunks_mut(w).enumerate() {
                widen(&src[(y0 + r) * w..][..w], &mut a);
                for (i, op) in ops.iter().enumerate() {
                    match &op.weights {
                        Some(k) => row_kernel(&a, &mut b, k, wrap, &mut buf),
                        None => row_box(&a, &mut b, op.n, wrap, &mut buf),
                    }
                    // The last stage divides into the row.
                    if i + 1 == ops.len() {
                        let d = op.div.expect("the last stage divides");
                        for (o, &v) in row.as_flattened_mut().iter_mut().zip(b.as_flattened()) {
                            *o = d.div(v) as u16;
                        }
                    } else {
                        normalise(&mut b, op.div);
                        std::mem::swap(&mut a, &mut b);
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
            let mut input = vec![[0u32; 4]; w];
            // Wrapped, rows are numbered from `base` (a multiple of `h` past the
            // reach), and the stages told the picture is that much taller each way:
            // they see no edge, and the rows beyond come from the other end.
            let base = h * (reach / h + 1);
            let mut feed = |st: &mut [Stage], i: usize, v: usize| {
                widen(&s1[v * w..][..w], &mut input);
                push(st, 0, i, if wrap { 2 * base + h } else { h }, Some(&input))
            };
            let mut emit = |j: Option<usize>, st: &[Stage]| {
                if let Some(j) = j.filter(|j| (y0..y1).contains(j)) {
                    let out = &st[st.len() - 1].out;
                    for (d, o) in band[(j - y0) * w..][..w].iter_mut().zip(out) {
                        *d = match finish {
                            Finish::Loss(l) => o.map(|v| (v as u16).saturating_sub(l)),
                            Finish::Floor => o.map(|v| v as u16 & 0xff00),
                        };
                    }
                }
            };
            if wrap {
                for v in y0 + base - reach..y1 + base + reach {
                    let j = feed(&mut st, v, v % h);
                    emit(j.and_then(|j| j.checked_sub(base)), &st);
                }
                return;
            }
            for i in y0.saturating_sub(reach)..h.min(y1 + reach) {
                let j = feed(&mut st, i, i);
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
    fn division_is_exact() {
        for n in [1u64, 2, 3, 5, 7, 9, 11, 17, 31, 63, 729, 4096, 24389, 32896] {
            let d = Div::new(n);
            let top = (TOP * n) as u32;
            // Every multiple of n and its neighbours, sampled; and the top.
            let step = (top / n as u32 / 20_000).max(1) as usize;
            let xs = (0..top / n as u32).step_by(step).flat_map(|q| {
                let m = q * n as u32;
                [m.saturating_sub(1), m, m + 1, m + (n / 2) as u32, (m + (n / 2) as u32).saturating_sub(1)]
            });
            for x in xs.chain([top, top - 1]) {
                assert_eq!(d.div(x) as u64, (x as u64 + n / 2) / n, "{x} / {n}");
            }
        }
    }

    /// Sums that would pass 32 bits are divided early.
    #[test]
    fn wide_boxes_divide_early() {
        let a = Axis::new(3000.0);
        let mut scale = 1u64;
        for o in &a.ops {
            scale *= o.n as u64;
            assert!(TOP * scale + scale / 2 <= i32::MAX as u64);
            if o.div.is_some() {
                scale = 1;
            }
        }
    }

    /// A flat field stays exactly flat (away from black edges), a point keeps its
    /// mass and spreads by the variance.
    #[test]
    fn flat_stays_and_points_spread() {
        let (w, h) = (160, 120);
        for var in [2.0, 25.0] {
            for wrap in [true, false] {
                let b = FBlur::new(var, var, wrap);
                let (mut s1, mut out) = (vec![[0u16; 4]; w * h], vec![[0u16; 4]; w * h]);
                let flat = vec![[12345u16, 0, 65280, 256]; w * h];
                b.across(&flat, &mut s1, w);
                b.down(&s1, &mut out, w, h, Finish::Floor);
                let inner = |i: usize| (20..w - 20).contains(&(i % w)) && (20..h - 20).contains(&(i / w));
                assert!(
                    out.iter()
                        .enumerate()
                        .filter(|&(i, _)| wrap || inner(i))
                        .all(|(_, p)| *p == [12288, 0, 65280, 256]),
                    "flat, var {var} wrap {wrap}"
                );
                let mut point = vec![[0u16; 4]; w * h];
                point[60 * w + 80] = [65280; 4];
                b.across(&point, &mut s1, w);
                b.down(&s1, &mut out, w, h, Finish::Loss(0));
                let (mut m, mut vx, mut vy) = (0.0, 0.0, 0.0);
                for (i, p) in out.iter().enumerate() {
                    let v = p[0] as f64;
                    let (x, y) = ((i % w) as f64 - 80.0, (i / w) as f64 - 60.0);
                    m += v;
                    vx += v * x * x;
                    vy += v * y * y;
                }
                assert!((m / 65280.0 - 1.0).abs() < 0.01, "mass {m}, var {var}");
                assert!(
                    (vx / m / var - 1.0).abs() < 0.06 && (vy / m / var - 1.0).abs() < 0.06,
                    "{} {}",
                    vx / m,
                    vy / m
                );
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
