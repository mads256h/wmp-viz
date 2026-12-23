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

use crate::raster::{self, Canvas};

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
    /// Every pixel this index.
    Fill(u8),
    /// Pixel writes: `Script::writes[writes]`, sorted by pixel (each pixel's in
    /// the order drawn), each pixel's starting at an index in `Script::runs[runs]`.
    Writes { writes: Range<usize>, runs: Range<usize> },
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
    /// The picture is bottom-up (its first row is the frame's last).
    pub flip: bool,
}

/// What the renders since the last take did.
#[derive(Clone, Debug, Default)]
pub struct Script {
    pub passes: Vec<Pass>,
    /// Pixel writes: the pixel's index, and the colour index | coverage << 8, the
    /// coverage in 1/65536 (1 to 65536, which replaces the pixel; see
    /// [`blend8`](crate::raster::blend8)).
    pub writes: Vec<[u32; 2]>,
    /// Where each pixel's writes start in `writes` (a pass's last run ends where
    /// its writes do).
    pub runs: Vec<u32>,
    /// The last render's presentation.
    pub present: Option<Present>,
}

impl Script {
    pub fn is_empty(&self) -> bool {
        self.passes.is_empty() && self.present.is_none()
    }
}

/// A shape on an 8-bit picture (`raster`), kept until the passes need the pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Shape {
    Rect { x0: f64, y0: f64, x1: f64, y1: f64, c: u8 },
    Line { x0: f64, y0: f64, x1: f64, y1: f64, width: f64, c: u8 },
    Disc { cx: f64, cy: f64, diameter: f64, c: u8 },
    Pixel { x: i32, y: i32, c: u8, a: f32 },
}

impl Shape {
    pub(crate) fn draw(self, cv: &mut impl Canvas) {
        match self {
            Shape::Rect { x0, y0, x1, y1, c } => raster::fill_rect(cv, x0, y0, x1, y1, c as u32),
            Shape::Line { x0, y0, x1, y1, width, c } => raster::line(cv, x0, y0, x1, y1, width, c as u32),
            Shape::Disc { cx, cy, diameter, c } => raster::disc(cv, cx, cy, diameter, c as u32),
            Shape::Pixel { x, y, c, a } => {
                let (r0, r1) = cv.rows();
                if (r0..r1).contains(&y) {
                    cv.blend(x, y, c as u32, a);
                }
            }
        }
    }
}

/// One band's writes and the sort's scratch.
#[derive(Debug, Default)]
struct Band {
    writes: Vec<[u32; 2]>,
    tmp: Vec<[u32; 2]>,
    counts: Vec<u32>,
    runs: Vec<u32>,
}

/// Rows `y0..y1` of a `w`×`h` picture whose drawing becomes writes.
struct BandRec<'a> {
    w: i32,
    h: i32,
    rows: (i32, i32),
    out: &'a mut Vec<[u32; 2]>,
}

impl Canvas for BandRec<'_> {
    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    fn rows(&self) -> (i32, i32) {
        self.rows
    }

    #[inline]
    fn blend(&mut self, x: i32, y: i32, c: u32, a: f32) {
        let a = raster::cov16(a);
        if a > 0 {
            self.out.push([(y * self.w + x) as u32, c & 255 | a << 8]);
        }
    }
}

impl Band {
    /// `shapes` on rows `y0..y1`: their writes in the order drawn, then sorted by
    /// pixel keeping that order (counting sorts by column, then row), and the runs.
    fn draw(&mut self, shapes: &[Shape], (w, h): (i32, i32), (y0, y1): (i32, i32)) {
        self.writes.clear();
        let mut cv = BandRec { w, h, rows: (y0, y1), out: &mut self.writes };
        for s in shapes {
            s.draw(&mut cv);
        }
        self.tmp.resize(self.writes.len(), [0; 2]);
        let (w, y0) = (w as u32, y0 as u32);
        by(&self.writes, &mut self.tmp, &mut self.counts, w, |p| p % w);
        by(&self.tmp, &mut self.writes, &mut self.counts, (y1 - y0 as i32).max(1) as u32, |p| p / w - y0);
        self.runs.clear();
        let mut last = u32::MAX;
        for (i, v) in self.writes.iter().enumerate() {
            if v[0] != last {
                self.runs.push(i as u32);
                last = v[0];
            }
        }
    }
}

/// `src` into `dst` by `key` (below `buckets`), stably.
fn by(src: &[[u32; 2]], dst: &mut [[u32; 2]], at: &mut Vec<u32>, buckets: u32, key: impl Fn(u32) -> u32) {
    at.clear();
    at.resize(buckets as usize + 1, 0);
    for v in src {
        at[key(v[0]) as usize + 1] += 1;
    }
    for i in 1..at.len() {
        at[i] += at[i - 1];
    }
    for v in src {
        let k = &mut at[key(v[0]) as usize];
        dst[*k as usize] = *v;
        *k += 1;
    }
}

/// Collects a visualization's script. Shapes are kept until a pass (or the take)
/// needs them, then drawn on threads by bands of rows (each band's writes sorted
/// by pixel there, so the bands join in order): the CPU's part of enhanced mode on
/// the GPU.
#[derive(Debug, Default)]
pub struct Recorder {
    script: Script,
    /// The picture's size (from the last reset).
    size: (i32, i32),
    shapes: Vec<Shape>,
    /// Kept from frame to frame (fresh memory costs more in page faults than the
    /// sort).
    bands: Vec<Band>,
}

impl Recorder {
    pub fn pass(&mut self, p: Pass) {
        self.flush();
        if let Pass::Reset { w, h } = p {
            self.size = (w as i32, h as i32);
        }
        self.script.passes.push(p);
    }

    pub(crate) fn shape(&mut self, s: Shape) {
        self.shapes.push(s);
    }

    pub fn present(&mut self, p: Present) {
        self.script.present = Some(p);
    }

    pub fn take(&mut self) -> Script {
        self.flush();
        core::mem::take(&mut self.script)
    }

    /// The shapes drawn into a writes pass.
    fn flush(&mut self) {
        if self.shapes.is_empty() {
            return;
        }
        let _t = crate::profile::span("record: draw shapes");
        let (w, h) = self.size;
        let t = crate::wmp::hires::threads(h as usize).max(1);
        self.bands.resize_with(t, Band::default);
        let rows = |k: usize| (h as usize * k / t) as i32;
        let shapes = &self.shapes;
        if t == 1 {
            self.bands[0].draw(shapes, (w, h), (0, h));
        } else {
            std::thread::scope(|s| {
                for (k, band) in self.bands.iter_mut().enumerate() {
                    s.spawn(move || band.draw(shapes, (w, h), (rows(k), rows(k + 1))));
                }
            });
        }
        let sc = &mut self.script;
        let (w0, r0) = (sc.writes.len(), sc.runs.len());
        for b in &self.bands[..t] {
            let base = sc.writes.len() as u32;
            sc.runs.extend(b.runs.iter().map(|&r| r + base));
            sc.writes.extend_from_slice(&b.writes);
        }
        if sc.writes.len() > w0 {
            sc.passes.push(Pass::Writes { writes: w0..sc.writes.len(), runs: r0..sc.runs.len() });
        }
        self.shapes.clear();
    }
}

/// A canvas of `w`×`h` 8-bit pixels whose drawing is recorded, a pixel at a time.
pub struct Rec<'a> {
    pub w: i32,
    pub h: i32,
    pub rec: &'a mut Recorder,
}

impl Canvas for Rec<'_> {
    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    fn blend(&mut self, x: i32, y: i32, c: u32, a: f32) {
        self.rec.shape(Shape::Pixel { x, y, c: c as u8, a });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::{Bytes, blend8};

    /// Shapes recorded (drawn on bands, sorted) and replayed give what drawing them
    /// one by one gives, and the runs mark each pixel's writes.
    #[test]
    fn recorded_shapes_replay_as_drawn() {
        let (w, h) = (173i32, 141i32);
        let mut state = 5u32;
        let mut r = move |n: f64| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (state >> 8) as f64 / (1 << 24) as f64 * n
        };
        let mut shapes = Vec::new();
        for i in 0..400 {
            let c = (i * 37 % 256) as u8;
            shapes.push(match i % 4 {
                0 => Shape::Line { x0: r(200.0) - 10.0, y0: r(160.0) - 10.0, x1: r(180.0), y1: r(150.0), width: r(6.0), c },
                1 => Shape::Disc { cx: r(173.0), cy: r(141.0), diameter: r(12.0), c },
                2 => Shape::Rect { x0: r(180.0) - 5.0, y0: r(150.0) - 5.0, x1: r(180.0), y1: r(150.0), c },
                _ => Shape::Pixel { x: r(173.0) as i32, y: r(141.0) as i32, c, a: r(1.2) as f32 },
            });
        }
        let mut want = vec![0u8; (w * h) as usize];
        for s in &shapes {
            s.draw(&mut Bytes { w, h, px: &mut want });
        }
        let mut rec = Recorder::default();
        rec.pass(Pass::Reset { w: w as u32, h: h as u32 });
        for s in &shapes {
            rec.shape(*s);
        }
        let script = rec.take();
        let mut got = vec![0u8; (w * h) as usize];
        for p in &script.passes {
            if let Pass::Writes { writes, runs } = p {
                let starts = &script.runs[runs.clone()];
                for (k, &s) in starts.iter().enumerate() {
                    let e = starts.get(k + 1).map_or(writes.end, |&e| e as usize);
                    let px = script.writes[s as usize][0];
                    for v in &script.writes[s as usize..e] {
                        assert_eq!(v[0], px, "a run is one pixel's");
                        let d = &mut got[px as usize];
                        *d = blend8(*d, v[1] as u8, v[1] >> 8);
                    }
                    if let Some(&n) = starts.get(k + 1) {
                        assert!(script.writes[n as usize][0] > px, "runs ascend");
                    }
                }
            }
        }
        assert!(want.iter().any(|&v| v != 0));
        assert_eq!(got, want);
    }
}
