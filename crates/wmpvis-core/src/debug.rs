//! Non-original helpers for development: not part of any faithful output.

use crate::{Surface, TimedLevel, Visualization};

/// A plain oscilloscope and spectrum view, for checking the audio input path
/// (for example the Web Audio to `TimedLevel` mapping) independently of any port.
pub struct Scope {
    surface: Surface,
}

impl Scope {
    pub fn new(width: usize, height: usize) -> Self {
        Self { surface: Surface::new(width, height) }
    }
}

impl Visualization for Scope {
    fn title(&self) -> &str {
        "Debug scope"
    }

    fn render(&mut self, levels: &TimedLevel) {
        let (w, h) = (self.surface.width(), self.surface.height());
        self.surface.erase();
        let half = h / 2;
        let colors = [0x00ff_6040, 0x0040_a0ff];
        for (ch, color) in colors.into_iter().enumerate() {
            for x in 0..w {
                // Spectrum in the lower half: bins 0..512 stretched over the width.
                let bin = x * 512 / w;
                let v = levels.frequency[ch][bin] as usize * half / 256;
                for y in h - v..h {
                    let p = &mut self.surface.row_mut(y)[x];
                    *p |= color & 0x7f7f7f;
                }
                // Waveform in the upper half.
                let s = levels.waveform[ch][x * 1024 / w] as usize;
                let y = (s * half / 256).min(half - 1);
                self.surface.row_mut(y)[x] = color;
            }
        }
    }

    fn frame(&self) -> &Surface {
        &self.surface
    }
}
