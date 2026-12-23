//! Putting a frame in a window, as the original did: the largest rectangle of the
//! frame's shape (or of the part shown, `zoom`) centred in the window, black bars
//! round it, each window pixel the frame pixel XP's `StretchBlt` (COLORONCOLOR)
//! picks ([`crate::gdi`]).
//!
//! [`Layout`] is the geometry as a few integers; [`source`] is the pixel rule, pure
//! integer arithmetic. The GPU presenters (`wmpvis-gpu`'s WGSL, the web page's GLSL)
//! compute the same from the same integers, and [`blit`] is the reference they are
//! tested against.

use crate::surface::Surface;

/// Where a `sw`×`sh` frame goes in a `dw`×`dh` window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Layout {
    /// The frame's size.
    pub src: [u32; 2],
    /// The part of the frame shown: left, top, width, height.
    pub crop: [u32; 4],
    /// Where it goes in the window: left, top, width, height.
    pub rect: [u32; 4],
    /// The window's size.
    pub window: [u32; 2],
}

impl Layout {
    /// The layout for a `sw`×`sh` frame in a `dw`×`dh` window, showing `zoom` (left,
    /// top, right, bottom; clamped to the frame) or all of it.
    pub fn new(sw: usize, sh: usize, dw: usize, dh: usize, zoom: Option<[i32; 4]>) -> Self {
        let crop = zoom
            .map(|[l, t, r, b]| {
                [l.max(0) as usize, t.max(0) as usize, (r.max(0) as usize).min(sw), (b.max(0) as usize).min(sh)]
            })
            .filter(|[l, t, r, b]| l < r && t < b)
            .unwrap_or([0, 0, sw, sh]);
        // The window shows the frame's shape; `crop` is the part of it shown.
        let (w, h) = if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
            (0, 0)
        } else if dw * sh <= dh * sw {
            (dw, dw * sh / sw)
        } else {
            (dh * sw / sh, dh)
        };
        let (x0, y0) = ((dw - w) / 2, (dh - h) / 2);
        let u = |v: usize| v as u32;
        Self {
            src: [u(sw), u(sh)],
            crop: [u(crop[0]), u(crop[1]), u(crop[2] - crop[0]), u(crop[3] - crop[1])],
            rect: [u(x0), u(y0), u(w), u(h)],
            window: [u(dw), u(dh)],
        }
    }

    /// The frame pixel window pixel `(x, y)` shows, or none (the bars).
    #[inline]
    pub fn at(&self, x: u32, y: u32) -> Option<(u32, u32)> {
        let [x0, y0, w, h] = self.rect;
        if x < x0 || y < y0 || x >= x0 + w || y >= y0 + h {
            return None;
        }
        let [cl, ct, cw, ch] = self.crop;
        Some((cl + source(x - x0, cw, w), ct + source(y - y0, ch, h)))
    }
}

/// XP's `StretchBlt` along one axis: the source pixel (of `s`) for destination pixel
/// `i` (of `d`): the one under its centre, `⌊(2i + 1)·s / 2d⌋`, except that sizes
/// one apart are copied straight across. In 32-bit integers up to 32767 pixels.
#[inline]
pub fn source(i: u32, s: u32, d: u32) -> u32 {
    if s.abs_diff(d) == 1 {
        return i.min(s - 1);
    }
    ((2 * i + 1) as u64 * s as u64 / (2 * d) as u64) as u32
}

/// The reference: `src` in a `dw`×`dh` window (`dst`, 0x00RRGGBB) as laid out.
pub fn blit(src: &Surface, layout: &Layout, dst: &mut [u32]) {
    let [dw, _] = layout.window;
    let [x0, y0, w, h] = layout.rect;
    let [cl, ct, cw, ch] = layout.crop;
    let xs: Vec<usize> = (0..w).map(|i| (cl + source(i, cw, w)) as usize).collect();
    for (y, row) in dst.chunks_exact_mut(dw as usize).enumerate() {
        let y = y as u32;
        if y < y0 || y >= y0 + h {
            row.fill(0);
            continue;
        }
        let s = src.row((ct + source(y - y0, ch, h)) as usize);
        let (a, b) = (x0 as usize, (x0 + w) as usize);
        row[..a].fill(0);
        for (d, &sx) in row[a..b].iter_mut().zip(&xs) {
            *d = s[sx];
        }
        row[b..].fill(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_is_gdis_rule() {
        for (s, d) in [(384, 1397), (384, 383), (384, 385), (256, 192), (1000, 7), (5, 2000), (288, 1048)] {
            let want = crate::gdi::stretch_map(s, d);
            for (i, &w) in want.iter().enumerate() {
                assert_eq!(source(i as u32, s as u32, d as u32) as usize, w, "{s}→{d} at {i}");
            }
        }
    }

    #[test]
    fn letterboxes() {
        let l = Layout::new(2, 1, 4, 4, None);
        assert_eq!(l.rect, [0, 1, 4, 2]);
        assert_eq!((l.at(0, 0), l.at(0, 1), l.at(3, 2)), (None, Some((0, 0)), Some((1, 0))));
        let mut s = Surface::new(2, 1);
        s.row_mut(0).copy_from_slice(&[0xff0000, 0x00ff00]);
        let mut dst = vec![7; 16];
        blit(&s, &l, &mut dst);
        assert_eq!(&dst[..4], &[0; 4]);
        assert_eq!(&dst[4..8], &[0xff0000, 0xff0000, 0x00ff00, 0x00ff00]);
        assert_eq!(&dst[12..], &[0; 4]);
    }

    #[test]
    fn zooms() {
        let mut s = Surface::new(4, 1);
        s.row_mut(0).copy_from_slice(&[1, 2, 3, 4]);
        let l = Layout::new(4, 1, 4, 1, Some([1, 0, 3, 1]));
        let mut dst = vec![0; 4];
        blit(&s, &l, &mut dst);
        assert_eq!(dst, [2, 2, 3, 3]);
    }
}
