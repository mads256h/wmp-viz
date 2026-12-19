//! Plenoptic's software canvas (the class at 0x4b8cd6e5 and its methods).
//!
//! Pixels are DIB dwords, `0xAARRGGBB`, rows bottom-up like the DIB section the
//! main canvas draws into. Only the 32 bpp paths are modelled: Plenoptic creates
//! every canvas at 32 bpp.

use crate::x87::ftol;

/// How [`Canvas::plot`] combines a colour with the pixel (+0x380).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    /// 0: replace the whole dword.
    #[default]
    Set,
    /// 1: per-byte saturating add (`paddusb` on the MMX path, all four bytes).
    Add,
    /// 2: per-byte average of the colour channels; alpha is left alone.
    Average,
}

#[derive(Clone, Debug, Default)]
pub struct Canvas {
    /// +4, +8.
    pub w: i32,
    pub h: i32,
    /// +0x37c.
    pub px: Vec<u32>,
    pub mode: Mode,
    /// +0x1038c: subtracted from every byte by [`Canvas::blur_into`].
    pub fade: u8,
    /// +0x384: whether [`Canvas::blit`] tints in [`Mode::Add`].
    pub tint_on: bool,
    /// +0x388: the colour [`Canvas::blit`] multiplies the sprite by.
    pub tint: u32,
}

fn add_sat(a: u32, b: u32) -> u32 {
    let mut r = 0;
    for s in (0..32).step_by(8) {
        r |= (((a >> s) & 0xff) + ((b >> s) & 0xff)).min(0xff) << s;
    }
    r
}

impl Canvas {
    pub fn new(w: i32, h: i32) -> Self {
        // The original allocates with `operator new` and never clears; nothing reads
        // the pixels before something writes them, except the border rows of
        // sprite canvases, which are cleared explicitly.
        Self { w, h, px: vec![0; (w.max(0) * h.max(0)) as usize], ..Self::default() }
    }

    /// 0x4b8d00f7: takes `other`'s size, reallocating (contents lost) if it changed.
    pub fn match_size(&mut self, other: &Canvas) {
        if self.w != other.w || self.h != other.h {
            self.w = other.w;
            self.h = other.h;
            self.px = vec![0; (self.w * self.h) as usize];
        }
    }

    /// 0x4b8cf2c9: fills every pixel with `c`.
    pub fn fill(&mut self, c: u32) {
        self.px.fill(c);
    }

    /// 0x4b8cf3ce. The original does not clip; out-of-buffer writes are dropped.
    pub fn plot(&mut self, x: i32, y: i32, c: u32) {
        let i = self.w.wrapping_mul(y).wrapping_add(x);
        let Some(p) = usize::try_from(i).ok().and_then(|i| self.px.get_mut(i)) else { return };
        *p = match self.mode {
            Mode::Set => c,
            Mode::Add => add_sat(*p, c),
            Mode::Average => {
                let mut r = *p & 0xff00_0000;
                for s in [0, 8, 16] {
                    r |= ((((*p >> s) & 0xff) + ((c >> s) & 0xff)) >> 1) << s;
                }
                r
            }
        };
    }

    /// 0x4b8cfa59: a Bresenham line between points given in [0, 1] of the canvas
    /// (scaled by `w - 1` and `h - 1`, truncated).
    pub fn line(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c: u32) {
        let fw = (self.w - 1) as f64;
        let fh = (self.h - 1) as f64;
        let (mut x, x1) = (ftol(x0 * fw), ftol(fw * x1));
        let (mut y, y1) = (ftol(y0 * fh), ftol(fh * y1));
        let (dx, dy) = (x1 - x, y1 - y);
        let (ax, ay) = (dx.abs(), dy.abs());
        let sx = if dx >= 0 { 1 } else { -1 };
        let sy = if dy >= 0 { 1 } else { -1 };
        self.plot(x, y, c);
        if 2 * ay < 2 * ax {
            let mut e = -ax;
            while x != x1 {
                e += 2 * ay;
                if e >= 0 {
                    y += sy;
                    e -= 2 * ax;
                }
                x += sx;
                self.plot(x, y, c);
            }
        } else {
            let mut e = -ay;
            while y != y1 {
                e += 2 * ax;
                if e >= 0 {
                    x += sx;
                    e -= 2 * ay;
                }
                y += sy;
                self.plot(x, y, c);
            }
        }
    }

    /// 0x4b8cfbc2: a vertical line from `(x, y0)` towards `y1` that plots every
    /// second pixel, `|y1 - y0| / 2` of them, fading from `c0` to `c1` in RGB
    /// (alpha stays `c0`'s).
    pub fn vline_gradient(&mut self, x: i32, y0: i32, y1: i32, c0: u32, c1: u32) {
        if y1 == y0 {
            return;
        }
        let step = if y1 >= y0 { 2 } else { -2 };
        let len = (y1 - y0).abs();
        let inv = 1.0 / (len as f64 * 0.5);
        let ch = |c: u32, s: u32| ((c >> s) & 0xff) as i32;
        let (mut r, mut g, mut b) = (ch(c0, 16) as f64, ch(c0, 8) as f64, ch(c0, 0) as f64);
        let dr = (ch(c1, 16) - ch(c0, 16)) as f64 * inv;
        let dg = (ch(c1, 8) - ch(c0, 8)) as f64 * inv;
        let db = (ch(c1, 0) - ch(c0, 0)) as f64 * inv;
        let mut y = y0;
        for _ in 0..len / 2 {
            let c = (c0 & 0xff00_0000)
                | (ftol(r) as u8 as u32) << 16
                | (ftol(g) as u8 as u32) << 8
                | ftol(b) as u8 as u32;
            self.plot(x, y, c);
            r += dr;
            g += dg;
            b += db;
            y += step;
        }
    }

    /// One pixel of 0x4b8cf117: the average of the four neighbours minus `fade`,
    /// per byte (MMX path: alpha too).
    fn blur_px(up: u32, down: u32, left: u32, right: u32, fade: u8) -> u32 {
        let mut r = 0;
        for s in (0..32).step_by(8) {
            let sum = ((up >> s) & 0xff) + ((down >> s) & 0xff) + ((left >> s) & 0xff) + ((right >> s) & 0xff);
            r |= (sum >> 2).saturating_sub(fade as u32) << s;
        }
        r
    }

    /// The pixels 0x4b8cf117 writes: from (1, 1) to the second-to-last of row
    /// `h - 2`, as one run, so the edge columns average across rows.
    fn blur_range(&self) -> std::ops::Range<usize> {
        let (w, h) = (self.w as isize, self.h as isize);
        let start = w + 1;
        let count = (h - 2) * w - 2;
        start.max(0) as usize..(start + count.max(0)) as usize
    }

    /// 0x4b8cf117 with `dst` a different canvas of the same size: writes the
    /// blurred, faded pixels of `self` into `dst`.
    pub fn blur_into(&self, dst: &mut Canvas) {
        let w = self.w as usize;
        let s = &self.px;
        for i in self.blur_range() {
            dst.px[i] = Self::blur_px(s[i - w], s[i + w], s[i - 1], s[i + 1], self.fade);
        }
    }

    /// 0x4b8cf117 with `dst` = `self`: in place, so the pixels above and to the
    /// left are already blurred when a pixel reads them.
    pub fn blur_in_place(&mut self) {
        let w = self.w as usize;
        for i in self.blur_range() {
            let s = &self.px;
            self.px[i] = Self::blur_px(s[i - w], s[i + w], s[i - 1], s[i + 1], self.fade);
        }
    }

    /// 0x4b8cefa5: `self` magnified by `zoom` about its centre into `dst`, nearest
    /// neighbour in 21.11 fixed point.
    pub fn zoom_into(&self, dst: &mut Canvas, zoom: f64) {
        let inv = 1.0 / zoom;
        let (w, h) = (self.w, self.h);
        let (x0, xh, y0, yh) = (w / -2, w / 2, h / -2, h / 2);
        let step = ftol(inv * 2048.0) as i64;
        let sx0 = ftol(x0 as f64 * inv * 2048.0 + ((xh as i64) << 11) as f64) as i64 + 0x400;
        let mut sy = ftol(y0 as f64 * inv * 2048.0 + ((yh as i64) << 11) as f64) as i64 + 0x400;
        let mut k = 0;
        for _ in y0..yh {
            let mut p = (sy & !0x7ff) * w as i64 + sx0;
            for _ in x0..xh {
                dst.px[k] = self.px[(p >> 11) as usize];
                k += 1;
                p += step;
            }
            sy += step;
        }
    }
}

/// The table at +0x38c: `a·b / 256`.
fn mul(a: u32, b: u32) -> u32 {
    a * b / 256
}

impl Canvas {
    /// 0x4b8d0a0a: a colour of 0 turns tinting off (but stays the tint).
    pub fn set_tint(&mut self, c: u32) {
        if c == 0 {
            self.tint_on = false;
        } else {
            self.tint = c;
            self.tint_on = true;
        }
    }

    /// 0x4b8cf528: draws `self` onto `dst` with its top left corner at
    /// (`x`, `y`) in [0, 1] of `dst`, clipped, combining by `self`'s mode:
    /// Set copies, Add adds the (tinted, if on) colour channels with saturation,
    /// Average averages the always tinted colour channels with `dst`'s.
    pub fn blit(&self, dst: &mut Canvas, x: f64, y: f64) {
        let oy = ftol(dst.h as f64 * y);
        let ox = ftol(dst.w as f64 * x);
        // IntersectRect with the destination.
        let (l, t) = (ox.max(0), oy.max(0));
        let r = ox.wrapping_add(self.w).min(dst.w);
        let b = oy.wrapping_add(self.h).min(dst.h);
        if l >= r || t >= b {
            return;
        }
        let tint = self.tint;
        for row in 0..b - t {
            let si = ((t - oy + row) * self.w + (l - ox)) as usize;
            let di = ((t + row) * dst.w + l) as usize;
            let src = &self.px[si..][..(r - l) as usize];
            for (d, &s) in dst.px[di..][..(r - l) as usize].iter_mut().zip(src) {
                if self.mode == Mode::Set {
                    *d = s;
                    continue;
                }
                let mut v = *d & 0xff00_0000;
                for sh in [0, 8, 16] {
                    let (dc, sc, tc) = ((*d >> sh) & 0xff, (s >> sh) & 0xff, (tint >> sh) & 0xff);
                    let c = match self.mode {
                        Mode::Add if self.tint_on => (dc + mul(tc, sc)).min(0xff),
                        Mode::Add => (dc + sc).min(0xff),
                        _ => (mul(tc, sc) + dc) >> 1,
                    };
                    v |= c << sh;
                }
                *d = v;
            }
        }
    }
}

/// 0x4b8d07ad: `n` colours from `c0` towards `c1` (exclusive), each byte stepped
/// in `f64` and truncated.
pub fn gradient(c0: u32, c1: u32, n: u32, out: &mut Vec<u32>) {
    let nf = n as f64;
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as i32;
    let mut acc = [0f64; 4];
    let mut d = [0f64; 4];
    for (k, s) in [0u32, 8, 16, 24].into_iter().enumerate() {
        acc[k] = ch(c0, s) as f64;
        d[k] = (ch(c1, s) - ch(c0, s)) as f64 / nf;
    }
    for _ in 0..n {
        let mut c = 0;
        for k in 0..4 {
            c |= (ftol(acc[k]) as u8 as u32) << (8 * k);
            acc[k] += d[k];
        }
        out.push(c);
    }
}
