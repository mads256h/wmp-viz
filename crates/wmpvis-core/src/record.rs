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
    /// transition, `t` (1/65536) of the way from the old map's position. With a
    /// `view` (`[part, jump]`, `wmp::hires::Flow`) only that part of the way, into
    /// the other picture, which [`Present::Indexed`]'s `view` shows; the picture
    /// stays.
    Remap { map: Map, old: Option<(Map, u32)>, view: Option<[i32; 2]> },
    /// The blur (`wmp::hires::Blur`): across with `kh`, down with `kv` (1/4096 each,
    /// odd lengths), the sum plus 0.1 rounded down through `ring`; the edges wrap or
    /// repeat.
    Blur { kh: Kernel, kv: Kernel, ring: Box<[u8; 256]>, wrap: bool },
    /// The edge strips (`rows` at the top and bottom, `cols` at the sides) through
    /// `lut`.
    Lut { lut: Box<[u8; 256]>, rows: u32, cols: u32 },

    // Colour pictures (`wmp::fblur::Px`: four channels in 1/256 of a level),
    // numbered.
    /// `n` new colour pictures of this size, all 0.
    CReset { w: u32, h: u32, n: u8 },
    /// Picture `src` blurred into `dst` (which may be `src`; `wmp::fblur`): the
    /// stages across, then down, outside the picture black or wrapped round, the
    /// result finished by `finish`.
    CBlur { src: u8, dst: u8, across: Stages, down: Stages, wrap: bool, finish: Finish },
    /// Picture `dst` from `src` between pixels, at each column's and row's position
    /// (`wmp::hires::cell`: first pixel, second, weight of the second in 1/256).
    CSample { src: u8, dst: u8, xs: Cells, ys: Cells },
    /// Colour writes: `Script::cwrites[writes]` on picture `pic`, sorted by pixel
    /// (each pixel's in order), each pixel's starting at an index in
    /// `Script::runs[runs]` (see [`apply16`]).
    CWrites { pic: u8, writes: Range<usize>, runs: Range<usize> },
    /// Cones added to picture `pic` (Plenoptic's particles; [`Sprites`]).
    CSprites { pic: u8, sprites: Arc<Sprites> },
    /// Vertical bars blended onto picture `pic` (Vox's spectrum; [`Bars`]).
    CBars { pic: u8, bars: Arc<Bars> },
    /// Picture `dst` from `src` at each pixel's map position (1/256 pixel), between
    /// pixels (as [`Pass::CSample`]); the first `top_rows` rows instead the average
    /// of `src` at the two `top` positions (Alchemy's shift).
    /// `part` (with `jump`) as `alchemy::hi::Flow` says; 0 remaps wholly.
    CRemap { src: u8, dst: u8, map: Map, top: [[i32; 2]; 2], top_rows: u32, part: u32, jump: i32 },
}

/// A bar a column, blended by its coverage of each pixel, in a colour from `c0`
/// at its middle to `c1` at its ends.
#[derive(Clone, Debug, Default)]
pub struct Bars {
    /// Each column's top and bottom (1/256 of a row; none if not below the top),
    /// and its half height (1/256 of a logical row).
    pub cols: Vec<[i32; 3]>,
    /// Each row's distance from the middle (1/256 of a logical row).
    pub rows: Vec<u32>,
    /// The colours (levels, by channel).
    pub c0: [i32; 3],
    pub c1: [i32; 3],
}

impl Bars {
    /// Pixel `(x, y)`'s blend, if its column has a bar there: how far (1/65536)
    /// towards which colour (1/256 of a level).
    #[inline]
    pub fn at(&self, x: usize, y: i32) -> Option<(u32, [u32; 3])> {
        let [y0, y1, v] = self.cols[x];
        if y1 <= y0 || y < y0 >> 8 || y >= (y1 + 255) >> 8 {
            return None;
        }
        // Half the coverage.
        let cov = (y1.min((y + 1) * 256) - y0.max(y * 256)).clamp(0, 256) as u32;
        let t = (self.rows[y as usize] * 256 / v as u32).min(256) as i32;
        let col = [0, 1, 2].map(|c| (self.c0[c] * 256 + (self.c1[c] - self.c0[c]) * t) as u32);
        Some((cov * 128, col))
    }
}

/// Cones of light, added: each pixel within a cone's radius gets
/// [`sprite_add`] of its brightness at that distance; additions saturate, so in
/// any order.
#[derive(Clone, Debug, Default)]
pub struct Sprites {
    /// Each column's and row's centre, in 1/64 of a logical pixel.
    pub xs: Vec<i32>,
    pub ys: Vec<i32>,
    /// The radius squared (1/64² units), and the brightness (1/256 of a level) at
    /// each distance squared up to it.
    pub r2: i32,
    pub lut: Arc<Vec<u32>>,
    /// Each cone: centre x, y (1/64), tint (0xRRGGBB) | grey << 24, then the
    /// columns `x0 | x1 << 16` and rows `y0 | y1 << 16` it may touch.
    pub list: Vec<[u32; 5]>,
}

impl Sprites {
    /// Draws the cones on rows `y0..y1` (`w` wide) as additions.
    pub fn paint(&self, (y0, y1): (i32, i32), w: usize, s: &mut Scratch) {
        s.gather((y1 - y0) as usize * w);
        for &[cx, cy, tint, xr, yr] in &self.list {
            let (ra, rb) = (((yr & 0xffff) as i32).max(y0), ((yr >> 16) as i32).min(y1));
            for ny in ra..rb {
                let dy = self.ys[ny as usize] - cy as i32;
                for nx in xr & 0xffff..xr >> 16 {
                    let dx = self.xs[nx as usize] - cx as i32;
                    let d2 = dx * dx + dy * dy;
                    if d2 <= self.r2 {
                        let i = (ny - y0) as usize * w + nx as usize;
                        s.add(i, sprite_add(tint, self.lut[d2 as usize]));
                    }
                }
            }
        }
        s.added(y0 as u32 * w as u32);
    }
}

/// A cone's addition (1/256 of a level) at brightness `g` (1/256): its tint times
/// that, grey; or orange (no blue, half the green, `g·255/256`).
#[inline]
pub fn sprite_add(tint: u32, g: u32) -> [u32; 3] {
    let t = |c: u32| (tint >> (8 * c)) & 255;
    if tint >> 24 != 0 {
        [0, 1, 2].map(|c| (t(c) * g + 128) >> 8)
    } else {
        let o = (g * 255 + 128) >> 8;
        [0, (t(1) * o + 256) >> 9, (t(2) * o + 128) >> 8]
    }
}

/// A blur's stages along one axis.
pub type Stages = Arc<Vec<Stage>>;

/// Per column (or row): the first pixel, the second and the second's weight (0-255).
pub type Cells = Arc<Vec<[u32; 3]>>;

/// One stage of a colour blur along an axis (`wmp::fblur`): each pixel the weighted
/// sum of the `n` round it (`weights` in 1/4096, symmetric; none: a box, all 1),
/// then, if `div` is not 0, divided by it rounding to the nearest.
#[derive(Clone, Debug)]
pub struct Stage {
    pub weights: Option<Vec<u32>>,
    pub n: u32,
    pub div: u32,
}

/// What happens to each channel after a colour blur.
#[derive(Clone, Copy, Debug)]
pub enum Finish {
    /// Less a fixed amount (1/256 of a level), floored at 0.
    Loss(u16),
    /// Rounded down to a whole level.
    Floor,
}

/// A colour write: `[pixel, op | t << 8, v0 | v1 << 16, v2 | v3 << 16]` (`t` in 24
/// bits, signed for a blend), applied by [`apply16`].
pub type CWrite = [u32; 4];

/// The colour write ops.
pub mod op {
    /// Each of the first three channels plus `v`, at most 255 levels.
    pub const ADD: u32 = 0;
    /// The first three channels `t` (1/65536, signed) of the way to `v`
    /// ([`super::blend16`]).
    pub const BLEND: u32 = 1;
    /// Every channel times `1 − t/256`, rounded.
    pub const SCALE: u32 = 2;
}

/// A channel `p` moved `t` (1/65536) of the way to `v`, rounded: in two halves, so
/// 32-bit products hold it (as `hires::mix`). Beyond 0–65536 it overshoots (or
/// moves away), kept within 0–255 levels.
#[inline]
pub fn blend16(p: u16, v: u16, t: i32) -> u16 {
    let d = v as i32 - p as i32;
    (p as i32 + ((d * (t >> 8) + ((d * (t & 255)) >> 8) + 128) >> 8)).clamp(0, 65280) as u16
}

/// A colour write on pixel `p`.
#[inline]
pub fn apply16(p: &mut [u16; 4], w: CWrite) {
    let v = [w[2] & 0xffff, w[2] >> 16, w[3] & 0xffff, w[3] >> 16];
    let t = w[1] >> 8;
    match w[1] & 255 {
        op::ADD => {
            for c in 0..3 {
                p[c] = (p[c] as u32 + v[c]).min(65280) as u16;
            }
        }
        op::BLEND => {
            // Signed (24 bits).
            let t = w[1] as i32 >> 8;
            for c in 0..3 {
                p[c] = blend16(p[c], v[c] as u16, t);
            }
        }
        _ => {
            for c in p.iter_mut() {
                *c = ((*c as u32 * (256 - t) + 128) >> 8) as u16;
            }
        }
    }
}

/// A colour write of `op` on pixel `i` (`t` as the op takes it; a blend's may be
/// negative, as `t as u32`).
#[inline]
pub fn cwrite(i: u32, op: u32, t: u32, v: [u32; 4]) -> CWrite {
    [i, op | t << 8, v[0] | v[1] << 16, v[2] | v[3] << 16]
}

/// Something drawn on a colour picture: given a band of rows, it adds its writes
/// to those rows to `Scratch::writes`, in the order they apply. The CPU applies
/// them at once, band by band ([`paint_now`]); recorded, they are sorted by pixel
/// and run on the GPU. Either way each pixel gets the same writes in the same order.
pub type Painter = Arc<dyn Fn((i32, i32), &mut Scratch) + Send + Sync>;

/// A band's writes, and room a painter may use (left as found: `cov` and `sums`
/// all 0).
#[derive(Default)]
pub struct Scratch {
    pub writes: Vec<CWrite>,
    pub cov: Vec<u16>,
    /// A value per pixel beside `cov` (it need not be cleared).
    pub tag: Vec<u32>,
    pub touched: Vec<u32>,
    sums: Vec<[u32; 3]>,
}

impl Scratch {
    /// Starts gathering additions on a band of `n` pixels ([`Scratch::add`]).
    pub fn gather(&mut self, n: usize) {
        if self.sums.len() < n {
            self.sums.resize(n, [0; 3]);
        }
        self.touched.clear();
    }

    /// Adds `v` to the band's pixel `i` (from its first): saturating additions give
    /// the same in any order, `min(p + Σv, 255 levels)`, so each pixel's are summed
    /// and written once ([`Scratch::added`]).
    #[inline]
    pub fn add(&mut self, i: usize, v: [u32; 3]) {
        let s = &mut self.sums[i];
        if *s == [0; 3] {
            if v == [0; 3] {
                return;
            }
            self.touched.push(i as u32);
        }
        for c in 0..3 {
            s[c] = (s[c] + v[c]).min(65280);
        }
    }

    /// The additions gathered, as writes (the band's first pixel `base`).
    pub fn added(&mut self, base: u32) {
        for &i in &self.touched {
            let [a, b, c] = std::mem::take(&mut self.sums[i as usize]);
            self.writes.push(cwrite(base + i, op::ADD, 0, [a, b, c, 0]));
        }
        self.touched.clear();
    }
}

/// Runs `p` on `pic` (`w` wide) now, by bands of rows on threads; `pool` keeps the
/// bands' scratch from call to call.
pub(crate) fn paint_now(pic: &mut [[u16; 4]], w: usize, p: &Painter, pool: &std::sync::Mutex<Vec<Scratch>>) {
    crate::wmp::hires::par_bands(pic, w, |y0, band| {
        let y1 = y0 + band.len() / w;
        let mut s = pool.lock().expect("pool").pop().unwrap_or_default();
        s.writes.clear();
        p((y0 as i32, y1 as i32), &mut s);
        let base = y0 * w;
        for &v in &s.writes {
            apply16(&mut band[v[0] as usize - base], v);
        }
        pool.lock().expect("pool").push(s);
    });
}

/// How the picture is shown.
#[derive(Clone, Debug)]
pub enum Present {
    /// The 8-bit picture through a palette.
    Indexed {
        /// Each index's colour (`0x00RRGGBB`, the frame's pixel format).
        lut: Box<[u32; 256]>,
        /// Every pixel this colour instead.
        fill: Option<u32>,
        /// The picture is bottom-up (its first row is the frame's last).
        flip: bool,
        /// The view a [`Pass::Remap`] made instead.
        view: bool,
    },
    /// Colour picture `pic`, each channel rounded to a level; or black.
    Colour { pic: u8, flip: bool, black: bool },
}

/// What the renders since the last take did.
#[derive(Clone, Debug, Default)]
pub struct Script {
    pub passes: Vec<Pass>,
    /// Pixel writes: the pixel's index, and the colour index | coverage << 8, the
    /// coverage in 1/65536 (1 to 65536, which replaces the pixel; see
    /// [`blend8`](crate::raster::blend8)).
    pub writes: Vec<[u32; 2]>,
    /// Colour writes (see [`CWrite`]).
    pub cwrites: Vec<CWrite>,
    /// Where each pixel's writes start in `writes` or `cwrites` (a pass's last run
    /// ends where its writes do).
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
        sort(&mut self.writes, &mut self.tmp, &mut self.counts, &mut self.runs, w, (y0, y1));
    }
}

/// `writes` (to rows `y0..y1` of a picture `w` wide) by pixel, each pixel's in
/// their order (counting sorts by column, then row), and where each pixel's start.
fn sort<const N: usize>(
    writes: &mut [[u32; N]],
    tmp: &mut Vec<[u32; N]>,
    counts: &mut Vec<u32>,
    runs: &mut Vec<u32>,
    w: i32,
    (y0, y1): (i32, i32),
) {
    tmp.resize(writes.len(), [0; N]);
    let (w, y0u) = (w as u32, y0 as u32);
    by(writes, tmp, counts, w, |p| p % w);
    by(tmp, writes, counts, (y1 - y0).max(1) as u32, |p| p / w - y0u);
    runs.clear();
    let mut last = u32::MAX;
    for (i, v) in writes.iter().enumerate() {
        if v[0] != last {
            runs.push(i as u32);
            last = v[0];
        }
    }
}

/// Threads, and bands of rows to draw a picture `h` high in: more bands than
/// threads, taken in turn, since drawings often fill some rows (a ring in the
/// middle) and leave others.
fn bands(h: i32) -> (usize, usize) {
    let t = crate::wmp::hires::threads(h as usize).max(1);
    (t, if t == 1 { 1 } else { (4 * t).min(h as usize / 8).max(t) })
}

/// `f` on each of `items` (with its index), on `t` threads taking them in turn.
fn on_threads<T: Send>(t: usize, items: &mut [T], f: impl Fn(usize, &mut T) + Sync) {
    if t <= 1 {
        return items.iter_mut().enumerate().for_each(|(k, v)| f(k, v));
    }
    let queue = std::sync::Mutex::new(items.iter_mut().enumerate());
    std::thread::scope(|s| {
        for _ in 0..t {
            s.spawn(|| {
                loop {
                    let Some((k, v)) = queue.lock().expect("queue").next() else { break };
                    f(k, v);
                }
            });
        }
    });
}

/// One band's colour writes and the sort's scratch.
#[derive(Default)]
struct CBand {
    s: Scratch,
    tmp: Vec<CWrite>,
    counts: Vec<u32>,
    runs: Vec<u32>,
}

/// `src` into `dst` by `key` of their first word (below `buckets`), stably.
fn by<const N: usize>(
    src: &[[u32; N]],
    dst: &mut [[u32; N]],
    at: &mut Vec<u32>,
    buckets: u32,
    key: impl Fn(u32) -> u32,
) {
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
#[derive(Default)]
pub struct Recorder {
    script: Script,
    /// The picture's size (from the last reset).
    size: (i32, i32),
    shapes: Vec<Shape>,
    /// Kept from frame to frame (fresh memory costs more in page faults than the
    /// sort).
    bands: Vec<Band>,
    /// Colour pictures: their size, the painters waiting (all on picture `cpic`),
    /// and the bands.
    csize: (i32, i32),
    painters: Vec<Painter>,
    cpic: u8,
    cbands: Vec<CBand>,
}

impl std::fmt::Debug for CBand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CBand({} writes)", self.s.writes.len())
    }
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Recorder({} passes)", self.script.passes.len())
    }
}

impl Recorder {
    pub fn pass(&mut self, p: Pass) {
        self.flush();
        self.flush_colour();
        match p {
            Pass::Reset { w, h } => self.size = (w as i32, h as i32),
            Pass::CReset { w, h, .. } => self.csize = (w as i32, h as i32),
            _ => {}
        }
        self.script.passes.push(p);
    }

    /// Draws `p` on colour picture `pic` (when a pass needs it).
    pub fn paint(&mut self, pic: u8, p: Painter) {
        if pic != self.cpic {
            self.flush_colour();
            self.cpic = pic;
        }
        self.painters.push(p);
    }

    pub(crate) fn shape(&mut self, s: Shape) {
        self.shapes.push(s);
    }

    pub fn present(&mut self, p: Present) {
        self.script.present = Some(p);
    }

    pub fn take(&mut self) -> Script {
        self.flush();
        self.flush_colour();
        core::mem::take(&mut self.script)
    }

    /// The painters run into a colour writes pass, on threads by bands of rows.
    fn flush_colour(&mut self) {
        if self.painters.is_empty() {
            return;
        }
        let _t = crate::profile::span("record: paint");
        let (w, h) = self.csize;
        let (t, bands) = bands(h);
        self.cbands.resize_with(bands, CBand::default);
        let rows = |k: usize| (h as usize * k / bands) as i32;
        let painters = &self.painters;
        let run = |k: usize, b: &mut CBand| {
            let r = (rows(k), rows(k + 1));
            b.s.writes.clear();
            {
                let _t = crate::profile::span("record: painters");
                for p in painters {
                    p(r, &mut b.s);
                }
            }
            let _t = crate::profile::span("record: sort");
            sort(&mut b.s.writes, &mut b.tmp, &mut b.counts, &mut b.runs, w, r);
        };
        on_threads(t, &mut self.cbands[..bands], run);
        let sc = &mut self.script;
        let (w0, r0) = (sc.cwrites.len(), sc.runs.len());
        for b in &self.cbands[..bands] {
            let base = sc.cwrites.len() as u32;
            sc.runs.extend(b.runs.iter().map(|&r| r + base));
            sc.cwrites.extend_from_slice(&b.s.writes);
        }
        if sc.cwrites.len() > w0 {
            sc.passes.push(Pass::CWrites { pic: self.cpic, writes: w0..sc.cwrites.len(), runs: r0..sc.runs.len() });
        }
        self.painters.clear();
    }

    /// The shapes drawn into a writes pass.
    fn flush(&mut self) {
        if self.shapes.is_empty() {
            return;
        }
        let _t = crate::profile::span("record: draw shapes");
        let (w, h) = self.size;
        let (t, bands) = bands(h);
        self.bands.resize_with(bands, Band::default);
        let rows = |k: usize| (h as usize * k / bands) as i32;
        let shapes = &self.shapes;
        on_threads(t, &mut self.bands[..bands], |k, band| band.draw(shapes, (w, h), (rows(k), rows(k + 1))));
        let sc = &mut self.script;
        let (w0, r0) = (sc.writes.len(), sc.runs.len());
        for b in &self.bands[..bands] {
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

/// For checks: `pic` (`w`×`h`) remapped now as [`Pass::CRemap`] says (pictures 0
/// into 1).
#[doc(hidden)]
pub fn remap_now(pic: &[[u16; 4]], w: usize, h: usize, pass: &Pass) -> Vec<[u16; 4]> {
    let Pass::CRemap { map, top, top_rows, part, jump, .. } = pass else { panic!("a remap") };
    let mut out = vec![[0; 4]; w * h];
    let flow = crate::wmp::hires::Flow { part: *part, jump: *jump };
    crate::alchemy::hi::remap(pic, &mut out, w, h, map, *top, *top_rows as usize, flow);
    out
}

/// For checks: `pic` (`w`×`h`) blurred now by `wmp::fblur` with these variances,
/// and the pass that records the same (pictures 0 into 1).
#[doc(hidden)]
pub fn blur_now(
    pic: &[[u16; 4]],
    w: usize,
    h: usize,
    var: (f64, f64),
    wrap: bool,
    finish: Finish,
) -> (Vec<[u16; 4]>, Pass) {
    let b = crate::wmp::fblur::FBlur::new(var.0, var.1, wrap);
    let (mut s1, mut out) = (vec![[0; 4]; w * h], vec![[0; 4]; w * h]);
    b.across(pic, &mut s1, w);
    b.down(&s1, &mut out, w, h, finish);
    (out, b.pass(0, 1, finish))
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
                0 => Shape::Line {
                    x0: r(200.0) - 10.0,
                    y0: r(160.0) - 10.0,
                    x1: r(180.0),
                    y1: r(150.0),
                    width: r(6.0),
                    c,
                },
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
