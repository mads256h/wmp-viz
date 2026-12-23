//! Anti-aliased drawing for enhanced mode: shapes in continuous coordinates, each
//! pixel shaded by how much of it the shape covers. Pixel `(x, y)` is the square
//! `[x, x + 1) × [y, y + 1)`; its centre is at `(x + 0.5, y + 0.5)`.
//!
//! Every shape visits a pixel at most once, so a shape blends cleanly over what is
//! below it. Shapes that overlap each other and should read as one (a polyline's
//! segments) go through a [`Mask`] instead, which keeps the largest coverage and
//! blends once.

use crate::surface::Surface;

/// Something to draw on, top-down.
pub trait Canvas {
    fn size(&self) -> (i32, i32);
    /// The rows it holds, `y0..y1` (all, unless it is one band of a picture drawn on
    /// threads: shapes then visit only these rows, in the picture's coordinates).
    fn rows(&self) -> (i32, i32) {
        (0, self.size().1)
    }
    /// Moves the pixel at `(x, y)` (on the canvas) towards `c` by `a` (0..=1).
    fn blend(&mut self, x: i32, y: i32, c: u32, a: f32);
    /// Pixels `x0..=x1` × `y0..=y1` (on the canvas) are about to change.
    fn touch(&mut self, _x0: i32, _y0: i32, _x1: i32, _y1: i32) {}
}

/// 0x00RRGGBB pixels.
impl Canvas for Surface {
    fn size(&self) -> (i32, i32) {
        (self.width() as i32, self.height() as i32)
    }

    fn blend(&mut self, x: i32, y: i32, c: u32, a: f32) {
        blend(&mut self.row_mut(y as usize)[x as usize], c, a);
    }
}

/// 8-bit values (palette indices) blended as numbers, `c` being one of them.
pub struct Bytes<'a> {
    pub w: i32,
    pub h: i32,
    pub px: &'a mut [u8],
}

impl Canvas for Bytes<'_> {
    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    fn blend(&mut self, x: i32, y: i32, c: u32, a: f32) {
        let a = cov16(a);
        if a > 0 {
            let d = &mut self.px[(y * self.w + x) as usize];
            *d = blend8(*d, c as u8, a);
        }
    }
}

/// Coverage (0..=1) in 1/65536, rounded; 0 for none (or NaN).
#[inline]
pub fn cov16(a: f32) -> u32 {
    if a >= 1.0 {
        65536
    } else if a > 0.0 {
        (a * 65536.0 + 0.5) as u32
    } else {
        0
    }
}

/// An 8-bit value `d` moved towards `c` by `a` (1/65536), rounded: integers only,
/// so a GPU repeats it exactly (`record`); 65536 gives `c`.
#[inline]
pub fn blend8(d: u8, c: u8, a: u32) -> u8 {
    let d = d as i32;
    ((d * 65536 + (c as i32 - d) * a as i32 + 32768) >> 16) as u8
}

/// One band of a 0x00RRGGBB picture (`w` × `h`), from row `y0`: drawing on it touches
/// only its rows.
pub struct Band<'a> {
    pub px: &'a mut [u32],
    pub w: i32,
    pub h: i32,
    pub y0: i32,
}

impl Canvas for Band<'_> {
    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    fn rows(&self) -> (i32, i32) {
        (self.y0, self.y0 + (self.px.len() / self.w.max(1) as usize) as i32)
    }

    fn blend(&mut self, x: i32, y: i32, c: u32, a: f32) {
        blend(&mut self.px[((y - self.y0) * self.w + x) as usize], c, a);
    }
}

/// A shape to draw, recorded so it can be drawn on bands on threads ([`draw_par`]).
#[derive(Clone, Copy, Debug)]
pub enum Op {
    Line { x0: f64, y0: f64, x1: f64, y1: f64, width: f64, c: u32 },
    Disc { cx: f64, cy: f64, diameter: f64, c: u32 },
}

/// Draws `ops` in order on `out`, on threads by bands of rows: every pixel sees the
/// same shapes in the same order as drawing them one by one, so the result is the
/// same, whatever the number of threads.
pub fn draw_par(out: &mut Surface, ops: &[Op]) {
    let (w, h) = (out.width(), out.height() as i32);
    crate::wmp::hires::par_bands_of(out.pixels_mut(), w, 8, |y0, px| {
        let mut band = Band { px, w: w as i32, h, y0: y0 as i32 };
        for op in ops {
            match *op {
                Op::Line { x0, y0, x1, y1, width, c } => line(&mut band, x0, y0, x1, y1, width, c),
                Op::Disc { cx, cy, diameter, c } => disc(&mut band, cx, cy, diameter, c),
            }
        }
    });
}

/// `dst` moved towards `c` by `a` (0..=1), per channel.
#[inline]
pub fn blend(dst: &mut u32, c: u32, a: f32) {
    if a >= 1.0 {
        *dst = c & 0xff_ffff;
        return;
    }
    if a <= 0.0 {
        return;
    }
    let mix = |sh: u32| {
        let d = (*dst >> sh & 0xff) as f32;
        let s = (c >> sh & 0xff) as f32;
        ((d + (s - d) * a + 0.5) as u32).min(255) << sh
    };
    *dst = mix(16) | mix(8) | mix(0);
}

/// How much of `[p, p + 1)` lies in `[a, b)`.
#[inline]
fn overlap(p: i32, a: f64, b: f64) -> f32 {
    let (l, r) = (a.max(p as f64), b.min(p as f64 + 1.0));
    (r - l).clamp(0.0, 1.0) as f32
}

/// The rectangle `[x0, x1) × [y0, y1)`, edges shaded by the share they cover.
pub fn fill_rect(cv: &mut impl Canvas, x0: f64, y0: f64, x1: f64, y1: f64, c: u32) {
    let (w, h) = cv.size();
    let rows = cv.rows();
    let (xa, xb) = ((x0.floor() as i32).max(0), (x1.ceil() as i32).min(w));
    let (ya, yb) = ((y0.floor() as i32).max(rows.0.max(0)), (y1.ceil() as i32).min(rows.1.min(h)));
    if xa >= xb || ya >= yb {
        return;
    }
    cv.touch(xa, ya, xb - 1, yb - 1);
    for y in ya..yb {
        let cy = overlap(y, y0, y1);
        for x in xa..xb {
            cv.blend(x, y, c, cy * overlap(x, x0, x1));
        }
    }
}

/// Coverage of a pixel whose centre is `d` from the middle of a stroke `width` wide.
#[inline]
fn stroke(d: f64, width: f64) -> f32 {
    let r = width.max(1.0) * 0.5;
    // Strokes thinner than a pixel are drawn a pixel wide, fainter.
    ((r + 0.5 - d).clamp(0.0, 1.0) * width.min(1.0)) as f32
}

/// Distance from `(px, py)` to the segment `(x0, y0)`–`(x1, y1)`.
#[inline]
fn segment_distance(px: f64, py: f64, x0: f64, y0: f64, x1: f64, y1: f64) -> f64 {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 { (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let (qx, qy) = (x0 + t * dx - px, y0 + t * dy - py);
    (qx * qx + qy * qy).sqrt()
}

/// Calls `f(x, y, coverage)` once for every pixel a segment `width` wide with round
/// ends touches: column by column (or row by row, along the longer axis), over the
/// span the stroke can reach in that column. Only rows `rows.0..rows.1` are visited
/// (a band of the picture: the coordinates stay the picture's, so the coverage is
/// the same whatever the bands).
pub(crate) fn segment_pixels(
    (w, h): (i32, i32),
    rows: (i32, i32),
    (x0, y0, x1, y1): (f64, f64, f64, f64),
    width: f64,
    mut f: impl FnMut(i32, i32, f32),
) {
    let r = width.max(1.0) * 0.5 + 1.0;
    let (dx, dy) = (x1 - x0, y1 - y0);
    let x_major = dx.abs() >= dy.abs();
    // Work in (u, v): u along the major axis, v across it.
    let (u0, v0, u1, v1, nu, nv) = if x_major { (x0, y0, x1, y1, w, h) } else { (y0, x0, y1, x1, h, w) };
    let (du, dv) = (u1 - u0, v1 - v0);
    // How far the stroke reaches across, measured along v.
    let len = (du * du + dv * dv).sqrt();
    let reach = if du.abs() > 1e-9 { r * len / du.abs() } else { r };
    let (mut ua, mut ub) = (((u0.min(u1) - r).floor() as i32).max(0), ((u0.max(u1) + r).ceil() as i32).min(nu));
    let (mut vlo, mut vhi) = (0, nv);
    if x_major {
        (vlo, vhi) = (rows.0.max(0), rows.1.min(nv));
    } else {
        (ua, ub) = (ua.max(rows.0), ub.min(rows.1));
    }
    for u in ua..ub {
        let uc = u as f64 + 0.5;
        let t = if du.abs() > 1e-9 { ((uc - u0) / du).clamp(0.0, 1.0) } else { 0.5 };
        let vc = v0 + t * dv;
        let (va, vb) = (((vc - reach).floor() as i32).max(vlo), ((vc + reach).ceil() as i32).min(vhi));
        for v in va..vb {
            let (px, py) = if x_major { (u, v) } else { (v, u) };
            let d = segment_distance(px as f64 + 0.5, py as f64 + 0.5, x0, y0, x1, y1);
            let a = stroke(d, width);
            if a > 0.0 {
                f(px, py, a);
            }
        }
    }
}

/// A line `width` wide with round ends.
pub fn line(cv: &mut impl Canvas, x0: f64, y0: f64, x1: f64, y1: f64, width: f64, c: u32) {
    let size = cv.size();
    let r = width.max(1.0) * 0.5 + 1.0;
    let (w, h) = size;
    let bx0 = ((x0.min(x1) - r).floor() as i32).clamp(0, w - 1);
    let bx1 = ((x0.max(x1) + r).ceil() as i32).clamp(0, w - 1);
    let by0 = ((y0.min(y1) - r).floor() as i32).clamp(0, h - 1);
    let by1 = ((y0.max(y1) + r).ceil() as i32).clamp(0, h - 1);
    if w <= 0 || h <= 0 {
        return;
    }
    cv.touch(bx0, by0, bx1, by1);
    let rows = cv.rows();
    segment_pixels(size, rows, (x0, y0, x1, y1), width, |x, y, a| cv.blend(x, y, c, a));
}

/// Coverage of a pixel whose centre is `d` from the centre of a dot `diameter` wide.
#[inline]
fn dot(d: f64, diameter: f64) -> f32 {
    stroke(d, diameter)
}

/// A round dot `diameter` wide centred on `(cx, cy)`.
pub fn disc(cv: &mut impl Canvas, cx: f64, cy: f64, diameter: f64, c: u32) {
    let (w, h) = cv.size();
    let r = diameter.max(1.0) * 0.5 + 1.0;
    let (xa, xb) = (((cx - r).floor() as i32).max(0), ((cx + r).ceil() as i32).min(w));
    let rows = cv.rows();
    let (ya, yb) = (((cy - r).floor() as i32).max(rows.0.max(0)), ((cy + r).ceil() as i32).min(rows.1.min(h)));
    if xa >= xb || ya >= yb {
        return;
    }
    cv.touch(xa, ya, xb - 1, yb - 1);
    for y in ya..yb {
        for x in xa..xb {
            let (ex, ey) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
            cv.blend(x, y, c, dot((ex * ex + ey * ey).sqrt(), diameter));
        }
    }
}

/// Coverage collected from several shapes that read as one (each pixel keeps its
/// largest coverage), then blended in one colour.
pub struct Mask {
    w: i32,
    h: i32,
    a: Vec<f32>,
    /// The pixels touched so far, each once.
    touched: Vec<u32>,
    /// Rows touched so far.
    rows: (i32, i32),
}

impl Mask {
    pub fn new(w: i32, h: i32) -> Self {
        Self { w, h, a: vec![0.0; (w.max(0) * h.max(0)) as usize], touched: Vec::new(), rows: (h, -1) }
    }

    /// A segment `width` wide with round ends (consecutive segments join smoothly).
    pub fn line(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, width: f64) {
        let (w, a, rows, touched) = (self.w, &mut self.a, &mut self.rows, &mut self.touched);
        segment_pixels((self.w, self.h), (0, self.h), (x0, y0, x1, y1), width, |x, y, c| {
            let i = (y * w + x) as usize;
            let p = &mut a[i];
            if *p == 0.0 {
                touched.push(i as u32);
            }
            *p = p.max(c);
            rows.0 = rows.0.min(y);
            rows.1 = rows.1.max(y);
        });
    }

    /// Blends `c` into `cv` by the coverage, and clears the mask.
    pub fn composite(&mut self, cv: &mut impl Canvas, c: u32) {
        let (r0, r1) = self.rows;
        if r1 < r0 {
            return;
        }
        cv.touch(0, r0, self.w - 1, r1);
        for &i in &self.touched {
            let p = &mut self.a[i as usize];
            cv.blend(i as i32 % self.w, i as i32 / self.w, c, *p);
            *p = 0.0;
        }
        self.touched.clear();
        self.rows = (self.h, -1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_edges_are_partial() {
        let mut s = Surface::new(4, 1);
        fill_rect(&mut s, 0.5, 0.0, 2.0, 1.0, 0xff_ffff);
        assert_eq!(s.pixels(), &[0x80_8080, 0xff_ffff, 0, 0]);
    }

    #[test]
    fn line_is_symmetric_and_solid_inside() {
        let mut s = Surface::new(21, 21);
        line(&mut s, 2.0, 10.5, 18.0, 10.5, 3.0, 0xff_ffff);
        // Rows 9..=11 are covered, 8 and 12 not.
        assert_eq!(s.row(10)[10], 0xff_ffff);
        assert_eq!(s.row(9)[10], 0xff_ffff);
        assert_eq!(s.row(11)[10], 0xff_ffff);
        assert_eq!(s.row(8)[10], 0);
        assert_eq!(s.row(9)[10], s.row(11)[10]);
    }

    #[test]
    fn mask_joins_without_doubling() {
        let mut s = Surface::new(30, 10);
        let mut m = Mask::new(30, 10);
        m.line(2.0, 5.0, 15.0, 5.3, 2.0);
        m.line(15.0, 5.3, 28.0, 5.0, 2.0);
        m.composite(&mut s, 0x00_ff00);
        let (mut a, mut b) = (Surface::new(30, 10), Surface::new(30, 10));
        line(&mut a, 2.0, 5.0, 15.0, 5.3, 2.0, 0x00_ff00);
        line(&mut b, 15.0, 5.3, 28.0, 5.0, 2.0, 0x00_ff00);
        // Every pixel has the larger of the two coverages, never their sum.
        for i in 0..s.pixels().len() {
            assert_eq!(s.pixels()[i], a.pixels()[i].max(b.pixels()[i]), "pixel {i}");
        }
    }

    /// Bands on threads draw exactly what one pass does.
    #[test]
    fn draw_par_matches_drawing_in_order() {
        let (w, h) = (301, 203);
        let mut seed = 12345u32;
        let mut r = |n: f64| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 8) as f64 / (1u32 << 24) as f64 * n - n * 0.1
        };
        let ops: Vec<Op> = (0..400)
            .map(|i| {
                let c = (i * 0x10_3050) & 0xff_ffff;
                if i % 3 == 0 {
                    Op::Disc { cx: r(w as f64), cy: r(h as f64), diameter: 0.5 + r(9.0).abs(), c }
                } else {
                    Op::Line {
                        x0: r(w as f64),
                        y0: r(h as f64),
                        x1: r(w as f64),
                        y1: r(h as f64),
                        width: 0.3 + r(6.0).abs(),
                        c,
                    }
                }
            })
            .collect();
        let mut one = Surface::new(w, h);
        for op in &ops {
            match *op {
                Op::Line { x0, y0, x1, y1, width, c } => line(&mut one, x0, y0, x1, y1, width, c),
                Op::Disc { cx, cy, diameter, c } => disc(&mut one, cx, cy, diameter, c),
            }
        }
        let mut par = Surface::new(w, h);
        draw_par(&mut par, &ops);
        assert!(one.pixels() == par.pixels());
        assert!(one.pixels().iter().filter(|&&p| p != 0).count() > w * h / 4);
    }

    #[test]
    fn disc_is_round() {
        let mut s = Surface::new(11, 11);
        disc(&mut s, 5.5, 5.5, 6.0, 0xff_ffff);
        assert_eq!(s.row(5)[5], 0xff_ffff);
        assert_eq!(s.row(0)[0], 0);
        assert_eq!(s.row(5)[2], s.row(2)[5]);
    }
}
