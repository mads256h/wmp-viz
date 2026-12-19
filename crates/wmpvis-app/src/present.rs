//! Scales a visualization frame to the window: nearest neighbour, aspect ratio
//! kept, black bars. The original stretched its surface to the window with
//! `StretchBlt`/Direct3D; matching that exactly is not a goal here.

use wmpvis_core::Surface;

/// Caches the source column/row of every window pixel for the current sizes.
#[derive(Default)]
pub struct Scaler {
    key: (usize, usize, usize, usize),
    /// Destination rectangle inside the window.
    rect: (usize, usize, usize, usize),
    xs: Vec<usize>,
    ys: Vec<usize>,
}

impl Scaler {
    fn update(&mut self, sw: usize, sh: usize, dw: usize, dh: usize) {
        if self.key == (sw, sh, dw, dh) {
            return;
        }
        self.key = (sw, sh, dw, dh);
        // Largest sw:sh rectangle that fits, centred.
        let (w, h) = if dw * sh <= dh * sw { (dw, dw * sh / sw) } else { (dh * sw / sh, dh) };
        let (x0, y0) = ((dw - w) / 2, (dh - h) / 2);
        self.rect = (x0, y0, w, h);
        self.xs = (0..w).map(|x| x * sw / w).collect();
        self.ys = (0..h).map(|y| y * sh / h).collect();
    }

    /// Draws `src` into `dst` (`dw` × `dh`, 0x00RRGGBB like [`Surface`]).
    pub fn blit(&mut self, src: &Surface, dst: &mut [u32], dw: usize, dh: usize) {
        let (sw, sh) = (src.width(), src.height());
        if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
            return;
        }
        self.update(sw, sh, dw, dh);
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
        Scaler::default().blit(&s, &mut dst, 4, 4);
        // 4x2 image centred vertically: rows 1 and 2.
        assert_eq!(&dst[0..4], &[0; 4]);
        assert_eq!(&dst[4..8], &[0xff0000, 0xff0000, 0x00ff00, 0x00ff00]);
        assert_eq!(&dst[8..12], &[0xff0000, 0xff0000, 0x00ff00, 0x00ff00]);
        assert_eq!(&dst[12..16], &[0; 4]);
    }
}
