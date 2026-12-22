//! wmp.dll's software surface for its GDI visualizations (Bars and Waves, …).
//!
//! The original is a DIB section whose depth follows the target DC
//! (`GetDeviceCaps(BITSPIXEL)`), with drawing primitives for 8/15/16/24/32 bits.
//! Only the 32-bit case is modelled: it is what any current desktop gives, and the
//! reference harness renders into a 32-bit DC. Coordinates are top-down (the DIB
//! is bottom-up, the primitives flip `y`).
//!
//! Every primitive grows a dirty rectangle (+0x518..+0x524), and presenting copies
//! only that rectangle to the DC; the rest of the DC is painted with the last fill
//! colour. [`Dib::present`] models that for a DC that is not a window's (the
//! harness's memory DC, where the original repaints everything every frame).

use crate::surface::Surface;

/// `COLORREF` (`0x00BBGGRR`) to a 32-bit pixel (`0x00RRGGBB`), as 0x4b8dcfb2 does
/// it: the top byte passes through.
#[inline]
pub fn pixel_of(c: u32) -> u32 {
    (c >> 16 & 0xff) + (c & 0xff) * 0x10000 + (c & 0xff00ff00)
}

/// An empty dirty rectangle, as the fill (0x4b8dde6e) leaves it.
const EMPTY: [i32; 4] = [i32::MAX, i32::MAX, i32::MIN + 1, i32::MIN + 1];

#[derive(Clone, Debug)]
pub struct Dib {
    w: i32,
    h: i32,
    px: Vec<u32>,
    /// left, top, right, bottom (exclusive): +0x518, +0x51c, +0x520, +0x524.
    dirty: [i32; 4],
    /// The last fill's `COLORREF` (+0x528, −1 = none yet) and pixel (+0x52c).
    fill_color: u32,
    fill_pixel: u32,
}

impl crate::raster::Canvas for Dib {
    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    fn blend(&mut self, x: i32, y: i32, c: u32, a: f32) {
        crate::raster::blend(&mut self.px[(y * self.w + x) as usize], c, a);
    }

    fn touch(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.grow(x0, y0, x1, y1);
    }
}

impl Dib {
    /// A new surface (0x4b71ab52 then 0x4b8c9135): contents undefined (zero here),
    /// dirty = everything, no fill colour yet.
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w: w as i32,
            h: h as i32,
            px: vec![0; w * h],
            dirty: [0, 0, w as i32, h as i32],
            fill_color: u32::MAX,
            fill_pixel: 0,
        }
    }

    pub fn width(&self) -> i32 {
        self.w
    }

    pub fn height(&self) -> i32 {
        self.h
    }

    pub fn pixels(&self) -> &[u32] {
        &self.px
    }

    #[inline]
    fn grow(&mut self, l: i32, t: i32, r: i32, b: i32) {
        let d = &mut self.dirty;
        if l < d[0] {
            d[0] = l;
        }
        if d[2] <= r {
            d[2] = r + 1;
        }
        if t < d[1] {
            d[1] = t;
        }
        if d[3] <= b {
            d[3] = b + 1;
        }
    }

    #[inline]
    fn span(&mut self, x0: i32, x1: i32, y: i32, c: u32) {
        let row = (y * self.w) as usize;
        self.px[row + x0 as usize..=row + x1 as usize].fill(c);
    }

    /// 0x4b8dd9b2: a filled rectangle, both corners inclusive, clipped. A rectangle
    /// one pixel wide goes to [`column`](Self::column).
    pub fn fill_rect(&mut self, mut x0: i32, mut ya: i32, mut x1: i32, mut yb: i32, c: u32) {
        if x1 < x0 {
            std::mem::swap(&mut x0, &mut x1);
        }
        x0 = x0.max(0);
        if self.w <= x1 {
            x1 = self.w - 1;
        }
        if x1 <= x0 {
            if x0 == x1 {
                self.column(x0, ya, yb, c);
            }
            return;
        }
        if ya < yb {
            std::mem::swap(&mut ya, &mut yb);
        }
        // yb is now the top, ya the bottom.
        yb = yb.max(0);
        if self.h <= ya {
            ya = self.h - 1;
        }
        if ya < yb {
            return;
        }
        self.grow(x0, yb, x1, ya);
        for y in yb..=ya {
            self.span(x0, x1, y, c);
        }
    }

    /// 0x4b8dd7f2: a vertical line, ends inclusive, clipped in `y`; `x` must be on
    /// the surface.
    pub fn column(&mut self, x: i32, mut ya: i32, mut yb: i32, c: u32) {
        if x < 0 || self.w <= x {
            return;
        }
        if ya < yb {
            std::mem::swap(&mut ya, &mut yb);
        }
        yb = yb.max(0);
        if self.h <= ya {
            ya = self.h - 1;
        }
        if ya < yb {
            return;
        }
        self.grow(x, yb, x, ya);
        for y in yb..=ya {
            self.px[(y * self.w + x) as usize] = c;
        }
    }

    /// 0x4b8dd5e2: a horizontal line, ends inclusive, clipped in `x`; `y` must be
    /// on the surface.
    pub fn hline(&mut self, mut x0: i32, mut x1: i32, y: i32, c: u32) {
        if y < 0 || self.h <= y {
            return;
        }
        if x1 < x0 {
            std::mem::swap(&mut x0, &mut x1);
        }
        x0 = x0.max(0);
        if self.w <= x1 {
            x1 = self.w - 1;
        }
        if x1 < x0 {
            return;
        }
        self.grow(x0, y, x1, y);
        self.span(x0, x1, y, c);
    }

    /// 0x4b8ddcf2: one pixel, if it is on the surface.
    pub fn set_pixel(&mut self, x: i32, y: i32, c: u32) {
        if x < 0 || self.w <= x || y < 0 || self.h <= y {
            return;
        }
        self.grow(x, y, x, y);
        self.px[(y * self.w + x) as usize] = c;
    }

    /// 0x4b8dd11e: a Bresenham line, both ends inclusive. Not clipped: nothing is
    /// drawn unless both ends are on the surface.
    pub fn line(&mut self, mut x1: i32, mut y1: i32, mut x2: i32, mut y2: i32, c: u32) {
        if x2 < x1 {
            std::mem::swap(&mut x1, &mut x2);
            std::mem::swap(&mut y1, &mut y2);
        }
        if x1 < 0 || self.w <= x2 {
            return;
        }
        let (top, bottom) = if y2 < y1 { (y2, y1) } else { (y1, y2) };
        if top < 0 || self.h <= bottom {
            return;
        }
        self.grow(x1, top, x2, bottom);
        let dx = x2 - x1;
        let dy = (y2 - y1).abs();
        let sy = if y2 < y1 { -1 } else { 1 };
        let w = self.w;
        let mut put = |x: i32, y: i32| self.px[(y * w + x) as usize] = c;
        if dy == 0 {
            self.span(x1, x2, y1, c);
        } else if dx == 0 {
            let mut y = y1;
            for _ in 0..=dy {
                put(x1, y);
                y += sy;
            }
        } else {
            let (mut x, mut y) = (x1, y1);
            put(x, y);
            if dx < dy {
                let mut e = -dy;
                for _ in 0..dy {
                    e += 2 * dx;
                    if e > 0 {
                        x += 1;
                        e -= 2 * dy;
                    }
                    y += sy;
                    put(x, y);
                }
            } else {
                let mut e = -dx;
                for _ in 0..dx {
                    e += 2 * dy;
                    if e > 0 {
                        y += sy;
                        e -= 2 * dx;
                    }
                    x += 1;
                    put(x, y);
                }
            }
        }
    }

    /// 0x4b8dde6e: fills with a `COLORREF`. A new colour fills everything; the same
    /// colour again only the dirty rectangle (if `partial`, else nothing). Either
    /// way the dirty rectangle is emptied, unless it already was.
    pub fn fill(&mut self, color: u32, partial: bool) {
        let d = &mut self.dirty;
        if d[2] < d[0] {
            return;
        }
        d[0] = d[0].max(0);
        d[1] = d[1].max(0);
        d[2] = d[2].min(self.w);
        d[3] = d[3].min(self.h);
        if color == self.fill_color {
            if partial {
                let [l, t, r, b] = *d;
                let p = self.fill_pixel;
                self.fill_rect(l, t, r - 1, b - 1, p);
            }
        } else {
            self.fill_color = color;
            self.fill_pixel = pixel_of(color);
            let (w, h, p) = (self.w, self.h, self.fill_pixel);
            self.fill_rect(0, 0, w - 1, h - 1, p);
        }
        self.dirty = EMPTY;
    }

    /// 0x4b8dcd55 into a non-window DC: the dirty rectangle comes from the surface,
    /// the rest is painted with the last fill colour (`FillRect` with a solid
    /// brush). The dirty rectangle is kept (clamped).
    pub fn present(&mut self, out: &mut Surface) {
        let d = &mut self.dirty;
        d[0] = d[0].max(0);
        d[1] = d[1].max(0);
        d[2] = d[2].min(self.w);
        d[3] = d[3].min(self.h);
        if d[2] <= d[0] || d[3] <= d[1] {
            *d = [0; 4];
        }
        let [l, t, r, b] = *d;
        // Before the first fill the brush colour is -1, which CreateSolidBrush
        // refuses, so nothing outside the rectangle is painted.
        let brush = (self.fill_color != u32::MAX).then(|| pixel_of(self.fill_color) & 0xffffff);
        for y in 0..self.h {
            let src = &self.px[(y * self.w) as usize..][..self.w as usize];
            let dst = out.row_mut(y as usize);
            if y < t || b <= y {
                if let Some(c) = brush {
                    dst.fill(c);
                }
            } else {
                if let Some(c) = brush {
                    dst[..l as usize].fill(c);
                    dst[r as usize..].fill(c);
                }
                dst[l as usize..r as usize].copy_from_slice(&src[l as usize..r as usize]);
            }
        }
    }
}
