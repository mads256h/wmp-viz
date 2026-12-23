//! Enhanced mode on the GPU: instead of drawing on its picture, a visualization
//! records what it does to it (a [`Script`]), and the host's GPU (`wmpvis-gpu`)
//! does it, exactly as the CPU would: every full-frame pass is integer arithmetic
//! on integer tables (`wmp::hires`), and shapes become pixel writes, applied in the
//! order drawn. The tables and the shapes' coverage are still made on the CPU.
//!
//! A host asks for it with [`Visualization::set_recording`](crate::Visualization::set_recording)
//! and takes what each [`render`](crate::Visualization::render) recorded with
//! [`take_script`](crate::Visualization::take_script); every script has to be run,
//! in order, since each frame starts from the last.

use std::ops::Range;
use std::sync::Arc;

/// A movement map: each pixel's source position, in 1/256 pixel (x, y). Shared, so
/// a host can keep it (on the GPU) while it stays the same; a new map is a new
/// allocation.
pub type Map = Arc<Vec<[i32; 2]>>;

/// Blur weights (1/4096).
pub type Kernel = Arc<Vec<u32>>;

/// An 8-bit picture's passes, in order.
#[derive(Clone, Debug)]
pub enum Pass {
    /// New pictures of this size, every pixel 0.
    Reset { w: u32, h: u32 },
    /// `Script::writes[range]`, in order.
    Writes(Range<usize>),
    /// Every pixel from its position in the map (`wmp::hires::remap`); during a
    /// transition, `t` (1/65536) of the way from the old map's position.
    Remap { map: Map, old: Option<(Map, u32)> },
    /// The blur (`wmp::hires::Blur`): across with `kh`, down with `kv` (1/4096 each,
    /// odd lengths), the sum plus 0.1 rounded down through `ring`; the edges wrap or
    /// repeat.
    Blur { kh: Kernel, kv: Kernel, ring: Box<[u8; 256]>, wrap: bool },
    /// The edge strips (`rows` at the top and bottom, `cols` at the sides) through
    /// `lut`.
    Lut { lut: Box<[u8; 256]>, rows: u32, cols: u32 },
}

/// How the picture is shown.
#[derive(Clone, Debug)]
pub struct Present {
    /// Each index's colour (`0x00RRGGBB`, the frame's pixel format).
    pub lut: Box<[u32; 256]>,
    /// Every pixel this colour instead.
    pub fill: Option<u32>,
}

/// What the renders since the last take did.
#[derive(Clone, Debug, Default)]
pub struct Script {
    pub passes: Vec<Pass>,
    /// Pixel writes: the pixel's index, and the colour index | coverage << 8, the
    /// coverage in 1/65536 (1 to 65536, which replaces the pixel; see
    /// [`blend8`](crate::raster::blend8)).
    pub writes: Vec<[u32; 2]>,
    /// The last render's presentation.
    pub present: Option<Present>,
}

impl Script {
    pub fn is_empty(&self) -> bool {
        self.passes.is_empty() && self.present.is_none()
    }
}

/// Collects a visualization's script.
#[derive(Debug, Default)]
pub struct Recorder {
    script: Script,
}

impl Recorder {
    pub fn pass(&mut self, p: Pass) {
        self.script.passes.push(p);
    }

    /// A pixel write (`a` in 1/65536, at least 1).
    #[inline]
    pub fn write(&mut self, i: u32, c: u8, a: u32) {
        let n = self.script.writes.len();
        self.script.writes.push([i, c as u32 | a << 8]);
        match self.script.passes.last_mut() {
            Some(Pass::Writes(r)) => r.end = n + 1,
            _ => self.script.passes.push(Pass::Writes(n..n + 1)),
        }
    }

    pub fn present(&mut self, p: Present) {
        self.script.present = Some(p);
    }

    pub fn take(&mut self) -> Script {
        core::mem::take(&mut self.script)
    }
}

/// A canvas of `w`×`h` 8-bit pixels whose drawing is recorded.
pub struct Rec<'a> {
    pub w: i32,
    pub h: i32,
    pub rec: &'a mut Recorder,
}

impl crate::raster::Canvas for Rec<'_> {
    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    fn blend(&mut self, x: i32, y: i32, c: u32, a: f32) {
        let a = crate::raster::cov16(a);
        if a > 0 {
            self.rec.write((y * self.w + x) as u32, c as u8, a);
        }
    }
}
