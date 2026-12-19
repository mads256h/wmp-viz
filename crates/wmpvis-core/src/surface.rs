//! 32-bit software framebuffers.

/// A top-down image of `0x00RRGGBB` pixels, the format of Alchemy's surfaces
/// (DirectDraw masks `ff0000/ff00/ff`, pitch = width * 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Surface {
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

impl Surface {
    pub fn new(width: usize, height: usize) -> Self {
        Self { width, height, pixels: vec![0; width * height] }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [u32] {
        &mut self.pixels
    }

    pub fn row(&self, y: usize) -> &[u32] {
        &self.pixels[y * self.width..][..self.width]
    }

    pub fn row_mut(&mut self, y: usize) -> &mut [u32] {
        &mut self.pixels[y * self.width..][..self.width]
    }

    /// Fills with black, like `CToleranceSurface::Erase`.
    pub fn erase(&mut self) {
        self.pixels.fill(0);
    }

    /// Writes the image as RGBA bytes (alpha 255), e.g. for a canvas `ImageData`.
    pub fn write_rgba(&self, out: &mut [u8]) {
        assert_eq!(out.len(), self.pixels.len() * 4);
        for (o, &p) in out.as_chunks_mut::<4>().0.iter_mut().zip(&self.pixels) {
            o.copy_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8, 0xff]);
        }
    }

    /// Writes the image as BGRX bytes, the layout of the harness's `frames.raw`.
    pub fn write_bgrx(&self, out: &mut [u8]) {
        assert_eq!(out.len(), self.pixels.len() * 4);
        for (o, &p) in out.as_chunks_mut::<4>().0.iter_mut().zip(&self.pixels) {
            o.copy_from_slice(&p.to_le_bytes());
        }
    }
}
