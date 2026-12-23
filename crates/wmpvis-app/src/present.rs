//! The CPU path to the window (softbuffer, when there is no usable GPU): the frame
//! laid out and picked as XP's `StretchBlt` (COLORONCOLOR) did
//! (`wmpvis_core::present`, the same rule the GPU path computes), with the source
//! column and row of every window pixel cached for the current sizes.

use wmpvis_core::Surface;
use wmpvis_core::present::{Layout, source};

#[derive(Default)]
pub struct Scaler {
    layout: Layout,
    xs: Vec<usize>,
    ys: Vec<usize>,
}

impl Scaler {
    /// Draws `src` into `dst` (`dw` × `dh`, 0x00RRGGBB like [`Surface`]).
    /// `zoom`, if given, is the part of `src` to show (left, top, right, bottom).
    pub fn blit(&mut self, src: &Surface, zoom: Option<[i32; 4]>, dst: &mut [u32], dw: usize, dh: usize) {
        let layout = Layout::new(src.width(), src.height(), dw, dh, zoom);
        if layout != self.layout {
            let [cl, ct, cw, ch] = layout.crop;
            let [_, _, w, h] = layout.rect;
            self.xs = (0..w).map(|i| (cl + source(i, cw, w)) as usize).collect();
            self.ys = (0..h).map(|i| (ct + source(i, ch, h)) as usize).collect();
            self.layout = layout;
        }
        let [x0, y0, w, h] = self.layout.rect.map(|v| v as usize);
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

    /// The cached path gives the reference's pixels.
    #[test]
    fn matches_the_reference() {
        let mut s = Surface::new(37, 23);
        for (i, p) in s.pixels_mut().iter_mut().enumerate() {
            *p = (i as u32).wrapping_mul(2_654_435_761) >> 8;
        }
        let mut sc = Scaler::default();
        for (dw, dh, zoom) in [(100, 80, None), (36, 22, None), (38, 24, None), (300, 90, Some([3, 2, 30, 20]))] {
            let mut a = vec![1; dw * dh];
            let mut b = vec![2; dw * dh];
            sc.blit(&s, zoom, &mut a, dw, dh);
            wmpvis_core::present::blit(&s, &Layout::new(37, 23, dw, dh, zoom), &mut b);
            assert_eq!(a, b, "{dw}x{dh} {zoom:?}");
        }
    }
}
