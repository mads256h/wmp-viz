//! GDI's `StretchBlt` with `COLORONCOLOR` (nearest neighbour), as Windows XP does it:
//! how a visualization drawn at its own size reached a window of another size (Battery's
//! Present, and the hosts' scaling of the fixed-size ones).
//!
//! Measured on a real XP SP3 (`harness/stretch_probe.c`, 70 axes from 5 to 2000 pixels,
//! 32-bit and 8-bit sources): each axis is separate, and destination pixel `i` takes source
//! pixel `⌊(2i + 1)·s / 2d⌋` (the source under its centre), except when the sizes differ by
//! exactly one: then the pixels are copied straight across and the last one is dropped or
//! repeated.

use crate::Surface;

/// The source index for each of `dst` destination pixels along an axis of `src` pixels.
pub fn stretch_map(src: usize, dst: usize) -> Vec<usize> {
    if src == 0 {
        return vec![0; dst];
    }
    if src.abs_diff(dst) == 1 {
        return (0..dst).map(|i| i.min(src - 1)).collect();
    }
    (0..dst).map(|i| (2 * i + 1) * src / (2 * dst)).collect()
}

/// `src`'s part `crop` (left, top, right, bottom) stretched into `dst` (`dw` × `dh`).
pub fn stretch_blt(src: &Surface, crop: [usize; 4], dst: &mut [u32], dw: usize, dh: usize) {
    let [l, t, r, b] = crop;
    let xs = stretch_map(r - l, dw);
    let ys = stretch_map(b - t, dh);
    for (row, &sy) in dst.chunks_exact_mut(dw).zip(&ys) {
        let s = src.row(t + sy);
        for (d, &sx) in row.iter_mut().zip(&xs) {
            *d = s[l + sx];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few of the probe's results on XP.
    #[test]
    fn matches_xp() {
        assert_eq!(&stretch_map(512, 384)[..8], &[0, 2, 3, 4, 6, 7, 8, 10]);
        assert_eq!(&stretch_map(256, 384)[..8], &[0, 1, 1, 2, 3, 3, 4, 5]);
        // Off by one: straight across, the last pixel dropped or repeated.
        assert_eq!(stretch_map(384, 383), (0..383).collect::<Vec<_>>());
        let up = stretch_map(384, 385);
        assert_eq!((up[383], up[384]), (383, 383));
        // Off by two: centres again.
        assert_eq!(stretch_map(384, 382)[381], 383);
        assert_eq!(stretch_map(7, 20), [0, 0, 0, 1, 1, 1, 2, 2, 2, 3, 3, 4, 4, 4, 5, 5, 5, 6, 6, 6]);
    }
}
