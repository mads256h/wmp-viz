//! Scales a visualization frame to the window, aspect ratio kept, black bars: picking
//! the pixels as XP's `StretchBlt` (COLORONCOLOR) does, with which the original put its
//! fixed-size pictures in the window (`wmpvis_core::gdi`).

use wmpvis_core::Surface;
use wmpvis_core::gdi::stretch_map;

/// Caches the source column/row of every window pixel for the current sizes.
#[derive(Default)]
pub struct Scaler {
    key: (usize, usize, usize, usize, [usize; 4]),
    /// Destination rectangle inside the window.
    rect: (usize, usize, usize, usize),
    xs: Vec<usize>,
    ys: Vec<usize>,
}

impl Scaler {
    fn update(&mut self, sw: usize, sh: usize, dw: usize, dh: usize, crop: [usize; 4]) {
        if self.key == (sw, sh, dw, dh, crop) {
            return;
        }
        self.key = (sw, sh, dw, dh, crop);
        // Largest sw:sh rectangle that fits, centred.
        let (w, h) = if dw * sh <= dh * sw { (dw, dw * sh / sw) } else { (dh * sw / sh, dh) };
        let (x0, y0) = ((dw - w) / 2, (dh - h) / 2);
        self.rect = (x0, y0, w, h);
        // The window shows the frame's shape; `crop` is the part of it shown.
        let [cl, ct, cr, cb] = crop;
        self.xs = stretch_map(cr - cl, w).into_iter().map(|x| cl + x).collect();
        self.ys = stretch_map(cb - ct, h).into_iter().map(|y| ct + y).collect();
    }

    /// Draws `src` into `dst` (`dw` × `dh`, 0x00RRGGBB like [`Surface`]).
    /// `zoom`, if given, is the part of `src` to show (left, top, right, bottom).
    pub fn blit(&mut self, src: &Surface, zoom: Option<[i32; 4]>, dst: &mut [u32], dw: usize, dh: usize) {
        let (sw, sh) = (src.width(), src.height());
        if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
            return;
        }
        let crop = zoom
            .map(|[l, t, r, b]| {
                [l.max(0) as usize, t.max(0) as usize, (r.max(0) as usize).min(sw), (b.max(0) as usize).min(sh)]
            })
            .filter(|[l, t, r, b]| l < r && t < b)
            .unwrap_or([0, 0, sw, sh]);
        self.update(sw, sh, dw, dh, crop);
        let (x0, y0, w, h) = self.rect;
        for (y, row) in dst.chunks_exact_mut(dw).enumerate().take(dh) {
            if y < y0 || y >= y0 + h {
                row.fill(0);
                continue;
            }
            let s = src.row(self.ys[y - y0]);
            row[..x0].fill(0);
            for (d, &sx) in row[x0..x0 + w].iter_mut().zip(&self.xs) {
                *d = s[sx];
            }
            row[x0 + w..].fill(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterboxes_and_scales() {
        let mut s = Surface::new(2, 1);
        s.row_mut(0).copy_from_slice(&[0xff0000, 0x00ff00]);
        let mut dst = vec![7; 4 * 4];
        Scaler::default().blit(&s, None, &mut dst, 4, 4);
        // 4x2 image centred vertically: rows 1 and 2.
        assert_eq!(&dst[0..4], &[0; 4]);
        assert_eq!(&dst[4..8], &[0xff0000, 0xff0000, 0x00ff00, 0x00ff00]);
        assert_eq!(&dst[8..12], &[0xff0000, 0xff0000, 0x00ff00, 0x00ff00]);
        assert_eq!(&dst[12..16], &[0; 4]);
    }

    #[test]
    fn zooms_into_a_rectangle() {
        let mut s = Surface::new(4, 1);
        s.row_mut(0).copy_from_slice(&[1, 2, 3, 4]);
        let mut dst = vec![0; 4];
        Scaler::default().blit(&s, Some([1, 0, 3, 1]), &mut dst, 4, 1);
        assert_eq!(dst, [2, 2, 3, 3]);
    }
}
