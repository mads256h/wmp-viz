//! Alchemy's enhanced mode: the picture at the window's native size, each channel
//! in 1/256 of a level (see `wmp::hires` for the logical/native scheme, and
//! `wmp::fblur`).
//!
//! The effects run as in the original, on the 384×288 reference geometry, so they
//! make the same `rand()` calls and choices; only their drawing comes here, mapped
//! onto the logical surface (the window's shape at the reference scale). The Shift
//! effect's tables are built for the logical surface (at the original's pace, see
//! `Shift::build_next_table`) and applied per native pixel:
//!
//! - the displacement of the logical pixels round each native pixel, interpolated
//!   (not across seams), as Ambience does; the MMX path's two-row drift (the shifted
//!   image lands two rows down) and its top rows, filled from the table's first two
//!   pixels, are kept: they are what everyone saw. The resulting native map (in
//!   1/256 pixel) is made when the table changes; each frame samples through it in
//!   integer arithmetic (`hires::bilerp`);
//! - the blur `(3·avg4 + c) / 4` as a Gaussian of its variance, 0.375 per axis,
//!   wrapping round the edges as the MMX code does, and rounded down to whole levels
//!   like its integer sums: flat areas keep their colour (the dim backgrounds that
//!   linger), detail fades (a fixed average loss would fade everything);
//! - lines as anti-aliased strokes with the cross-section each `CTLineRender` mode
//!   gives (measured: `wave.rs`, test `line_profiles`), the balls' discs and rims
//!   at full precision.
//!
//! Smooth motion: the frames run as above, once a frame of time; renders between
//! show the latest picture flowed on (`set_view`): each pixel part of the way
//! along the table's displacement ([`Flow`]), resampled once (never fed back, so
//! nothing compounds), until the next frame takes over.

use std::sync::Arc;

use crate::Surface;
use crate::raster;
use crate::record::{Map, Painter, Pass, Present, Recorder, Scratch, cwrite, op, paint_now};
use crate::wmp::fblur::{FBlur, Finish, Px};
use crate::wmp::hires::{Flow, Hi, Pos, bilerp, cell as fcell, par_bands};
use crate::x87::fcos;

/// The pictures' numbers in a recording: the picture and the shift's staging one.
const CUR: u8 = 0;
const STAGE: u8 = 1;

/// `src` (`w`×`h`) at a position, between pixels.
#[inline(always)]
fn sample(src: &[Px], w: usize, h: usize, [x, y]: Pos) -> Px {
    let (x0, x1, fx) = fcell(x, w);
    let (y0, y1, fy) = fcell(y, h);
    let (a, b, c, d) = (src[y0 * w + x0], src[y0 * w + x1], src[y1 * w + x0], src[y1 * w + x1]);
    core::array::from_fn(|k| bilerp(a[k] as u32, b[k] as u32, c[k] as u32, d[k] as u32, fx, fy) as u16)
}

/// How an effect's reference coordinates map onto the logical surface.
#[derive(Clone, Copy, Debug)]
pub enum Place {
    /// The reference box centred: shapes at the centre (SuperStar).
    Centred,
    /// Stretched over the surface: what wanders the screen (AtomBalls).
    Spread,
    /// Centred and scaled by `k` about `(cx, cy)`: lines across the whole surface
    /// (WonderWave).
    Scaled { cx: f64, cy: f64, k: f64 },
}

pub struct AlchemyHi {
    pub(crate) hi: Hi,
    /// The logical size.
    pub lw: i32,
    pub lh: i32,
    /// The picture (the front surface) and the shift's staging picture.
    cur: Vec<Px>,
    stage: Vec<Px>,
    s1: Vec<Px>,
    blur: FBlur,
    /// The stroke being gathered: segments (logical points) and their colours.
    segs: Vec<([f64; 4], u32)>,
    /// The shift's working data, kept between frames: each logical pixel's
    /// displacement, whether its cell straddles a seam, and each native column's
    /// logical cell.
    disp: Vec<[f32; 2]>,
    seam: Vec<bool>,
    cols: Vec<(f64, usize, usize, f32)>,
    /// The shift's native map, the table it was made from, and the top rows' two
    /// source positions and count.
    map: Map,
    table: Vec<u32>,
    top: ([Pos; 2], usize),
    pub out: Surface,
    /// Recording for the GPU (`record`): the pictures stay empty.
    pub rec: Option<Recorder>,
    /// The painters' scratch, drawing now.
    pool: crate::par::Spin<Vec<Scratch>>,
    /// Smooth motion: whether the latest frame shifted, and how far on (1/256) the
    /// picture is shown.
    shifted: bool,
    view: u32,
}

impl AlchemyHi {
    pub(crate) fn new(hi: Hi, lw: i32, lh: i32, record: bool) -> Self {
        let n = if record { 0 } else { (hi.nw * hi.nh) as usize };
        let rec = record.then(|| {
            let mut r = Recorder::default();
            r.pass(Pass::CReset { w: hi.nw as u32, h: hi.nh as u32, n: 2 });
            r
        });
        Self {
            hi,
            lw,
            lh,
            cur: vec![[0; 4]; n],
            stage: vec![[0; 4]; n],
            s1: vec![[0; 4]; n],
            // The MMX blur wraps round: the top row's upper neighbour is the bottom
            // row, the first column's left one the row before's last pixel.
            blur: FBlur::new(0.375 * hi.kx * hi.kx, 0.375 * hi.ky * hi.ky, true),
            segs: Vec::new(),
            disp: Vec::new(),
            seam: Vec::new(),
            cols: Vec::new(),
            map: Map::default(),
            table: Vec::new(),
            top: ([[0; 2]; 2], 0),
            out: Surface::new(hi.nw as usize, hi.nh as usize),
            rec,
            pool: Default::default(),
            shifted: false,
            view: 0,
        }
    }

    /// A frame begins: nothing shifted yet.
    pub fn begin_frame(&mut self) {
        self.shifted = false;
    }

    /// Smooth motion: the picture shown `frac` of a frame on (0: as it is).
    pub fn set_view(&mut self, frac: f64) {
        self.view = (frac * 256.0).round().clamp(0.0, 255.0) as u32;
    }

    /// Where a reference point lands on the logical surface: the reference box
    /// centred.
    pub fn centred(&self, x: f64, y: f64) -> (f64, f64) {
        (x + (self.lw - self.hi.rw) as f64 * 0.5, y + (self.lh - self.hi.rh) as f64 * 0.5)
    }

    /// Where a reference point lands spread over the whole surface (for what
    /// wanders the screen: AtomBalls).
    pub fn spread(&self, x: f64, y: f64) -> (f64, f64) {
        (x * self.lw as f64 / self.hi.rw as f64, y * self.lh as f64 / self.hi.rh as f64)
    }

    /// Where a reference point lands by `place`.
    pub fn place(&self, place: Place, x: f64, y: f64) -> (f64, f64) {
        match place {
            Place::Centred => self.centred(x, y),
            Place::Spread => self.spread(x, y),
            Place::Scaled { cx, cy, k } => self.centred(cx + (x - cx) * k, cy + (y - cy) * k),
        }
    }

    /// The logical surface's diagonal over the reference's.
    pub fn diagonal_ratio(&self) -> f64 {
        let d = |w: i32, h: i32| ((w * w + h * h) as f64).sqrt();
        d(self.lw, self.lh) / d(self.hi.rw, self.hi.rh)
    }

    /// `CToleranceShiftData::PerformShift` (MMX path) at native size: `table`
    /// (`lw`×`lh`, `dst[i] = src[table[i]]`) applied two rows down, blurred.
    pub fn shift(&mut self, table: &[u32]) {
        let _t = crate::profile::span("shift");
        let hi = self.hi;
        let (lw, lh) = (self.lw as usize, self.lh as usize);
        let (w, h) = (hi.nw as usize, hi.nh as usize);
        if table.len() != lw * lh {
            return;
        }
        if self.table != table {
            self.build_map(table);
            self.table.clear();
            self.table.extend_from_slice(table);
        }
        self.shifted = true;
        let ([p, q], top_rows) = self.top;
        if let Some(rec) = &mut self.rec {
            let map = self.map.clone();
            let top_rows = top_rows as u32;
            rec.pass(Pass::CRemap { src: CUR, dst: STAGE, map, top: [p, q], top_rows, part: 0, jump: 0 });
            return rec.pass(self.blur.pass(STAGE, CUR, Finish::Floor));
        }
        remap(&self.cur, &mut self.stage, w, h, &self.map, [p, q], top_rows, Flow::default());
        self.blur.across(&self.stage, &mut self.s1, w);
        self.blur.down(&self.s1, &mut self.cur, w, h, Finish::Floor);
    }

    /// The shift's native map for `table`: each native pixel's source position.
    fn build_map(&mut self, table: &[u32]) {
        let _t = crate::profile::span("shift map");
        let hi = self.hi;
        let (lw, lh) = (self.lw as usize, self.lh as usize);
        let w = hi.nw as usize;
        let cell = |p: f64, n: usize| {
            let p = p.clamp(0.0, (n - 1) as f64);
            let i = (p as usize).min(n - 1);
            (i, (i + 1).min(n - 1), (p - i as f64) as f32)
        };
        // Each logical pixel's displacement, then whether the cell from it to its
        // right and lower neighbours straddles a seam (neighbours more than 1.5 apart).
        self.disp.clear();
        self.disp.extend(table.iter().enumerate().map(|(i, &t)| {
            let (x, y, t) = (i % lw, i / lw, t as usize);
            [(t % lw) as f32 - x as f32, (t / lw) as f32 - y as f32]
        }));
        let disp = &self.disp;
        self.seam.clear();
        self.seam.extend((0..lw * lh).map(|i| {
            let (x, y) = (i % lw, i / lw);
            let (xb, yb) = ((x + 1).min(lw - 1), (y + 1).min(lh - 1));
            let q = [disp[i], disp[y * lw + xb], disp[yb * lw + x], disp[yb * lw + xb]];
            let spread = |c: usize| {
                let (lo, hi) = q.iter().fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v[c]), h.max(v[c])));
                hi - lo
            };
            spread(0).max(spread(1)) > 1.5
        }));
        let seam = &self.seam;
        self.cols.clear();
        self.cols.extend((0..w).map(|nx| {
            let lx = hi.lx(nx as i32);
            let (xa, xb, fx) = cell(lx, lw);
            (lx, xa, xb, fx)
        }));
        let cols = &self.cols;
        let point = |t: u32| hi.native((t as usize % lw) as f64, (t as usize / lw) as f64);
        let top_rows = (0..hi.nh).take_while(|&y| hi.ly(y) - 2.0 < -0.5).count();
        self.top = ([point(table[0]), point(table[1])], top_rows);
        let map = Map::make_mut(&mut self.map);
        map.resize(w * hi.nh as usize, [0; 2]);
        par_bands(map, w, |y0, band| {
            for (r, row) in band.chunks_mut(w).enumerate() {
                let ly = hi.ly((y0 + r) as i32) - 2.0;
                if ly < -0.5 {
                    continue;
                }
                let (ya, yb, fy) = cell(ly, lh);
                let (ra, rb) = (&disp[ya * lw..][..lw], &disp[yb * lw..][..lw]);
                let seam_row = &seam[ya * lw..][..lw];
                for (d, &(lx, xa, xb, fx)) in row.iter_mut().zip(cols) {
                    let q = [ra[xa], ra[xb], rb[xa], rb[xb]];
                    let [dx, dy] = if seam_row[xa] {
                        q[(fx >= 0.5) as usize + 2 * (fy >= 0.5) as usize]
                    } else {
                        let lerp =
                            |a: [f32; 2], b: [f32; 2], t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                        lerp(lerp(q[0], q[1], fx), lerp(q[2], q[3], fx), fy)
                    };
                    *d = hi.native(lx + dx as f64, ly + dy as f64);
                }
            }
        });
    }

    /// Adds a segment (logical points) to the stroke being gathered.
    pub fn segment(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c: u32) {
        self.segs.push(([x0, y0, x1, y1], c));
    }

    /// Draws the gathered segments as one stroke in a `CTLineRender` mode, each
    /// pixel once (by the segment that covers it most), inside `margin` logical
    /// pixels of the edges.
    pub fn stroke(&mut self, mode: i32, blend: f32, margin: i32) {
        let _t = crate::profile::span("stroke");
        if self.segs.is_empty() {
            return;
        }
        // Cross-sections: the core pixel's strength and its neighbours' across.
        let (core, side) = match mode {
            0 => (0.09, 0.0),
            1 => (1.0, 0.55),
            _ => (0.6 + 0.12 * (0.5 - blend) / 0.4, 0.4 + 0.15 * (0.5 - blend) / 0.4),
        };
        let hi = self.hi;
        let (kx, ky, k) = (hi.kx, hi.ky, hi.k());
        let w = hi.nw as usize;
        let m = margin.max(2) as f64;
        let (x_lo, x_hi) = (m * kx, (self.lw as f64 - m) * kx);
        let (y_lo, y_hi) = (m * ky, (self.lh as f64 - m) * ky);
        let segs: Vec<([f64; 4], u32)> =
            self.segs.drain(..).map(|(s, c)| ([s[0] * kx, s[1] * ky, s[2] * kx, s[3] * ky], c)).collect();
        let reach = 1.5 * k + 1.0;
        self.paint(Arc::new(move |(y0, y1), s: &mut Scratch| {
            let n = (y1 - y0) as usize * w;
            if s.cov.len() < n {
                s.cov.resize(n, 0);
                s.tag.resize(n, 0);
            }
            s.touched.clear();
            let (top, bottom) = (y0 as f64 - reach, y1 as f64 + reach);
            for &([x0, sy0, x1, sy1], c) in &segs {
                if sy0.max(sy1) < top || sy0.min(sy1) > bottom {
                    continue;
                }
                crate::raster::segment_pixels((w as i32, hi.nh), (y0, y1), (x0, sy0, x1, sy1), 3.0 * k, |x, y, _| {
                    let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                    if px < x_lo || px >= x_hi || py < y_lo || py >= y_hi {
                        return;
                    }
                    let d = seg_distance(px, py, x0, sy0, x1, sy1);
                    // Coverage of the core (a logical pixel wide) and of the whole (3).
                    let c1 = (0.5 * k + 0.5 - d).clamp(0.0, 1.0);
                    let c3 = (1.5 * k + 0.5 - d).clamp(0.0, 1.0);
                    // Coverage in 1/65535.
                    let a = ((core as f64 * c1 + side as f64 * (c3 - c1)) * 65535.0 + 0.5) as u16;
                    let i = (y - y0) as usize * w + x as usize;
                    let p = &mut s.cov[i];
                    if *p == 0 && a > 0 {
                        s.touched.push(i as u32);
                    }
                    if a > *p {
                        *p = a;
                        s.tag[i] = c;
                    }
                });
            }
            let base = y0 as u32 * w as u32;
            for &i in &s.touched {
                let a = std::mem::take(&mut s.cov[i as usize]) as f32 / 65535.0;
                let c = lanes16(s.tag[i as usize]);
                s.writes.push(cwrite(base + i, op::BLEND, raster::cov16(a), c));
            }
        }));
    }

    /// `CTStrongRenderAtomBalls::DrawBall` at full precision: centre and radius in
    /// logical pixels (points).
    pub fn ball(&mut self, cx: f64, cy: f64, r: f64, strength: f32, color: u32, rim: u32) {
        let _t = crate::profile::span("ball");
        if r <= 0.0 {
            return;
        }
        let hi = self.hi;
        let w = hi.nw as usize;
        let (color, rim) = (lanes16(color), lanes16(rim));
        let reach = r + 3.2;
        let (na, nb) =
            (((cx - reach) * hi.kx).floor().max(0.0) as i32, ((cx + reach) * hi.kx).ceil().min(hi.nw as f64) as i32);
        let (lw, lh) = (self.lw as f64, self.lh as f64);
        self.paint(Arc::new(move |(y0, y1), s: &mut Scratch| {
            let ma = ((cy - reach) * hi.ky).floor().max(y0 as f64) as i32;
            let mb = ((cy + reach) * hi.ky).ceil().min(y1 as f64) as i32;
            for ny in ma..mb {
                let y = (ny as f64 + 0.5) / hi.ky;
                if y >= lh {
                    continue;
                }
                for nx in na..nb {
                    let x = (nx as f64 + 0.5) / hi.kx;
                    if x >= lw {
                        continue;
                    }
                    let (dx, dy) = (x - cx, y - cy);
                    let mut t = (r * r - (dx * dx + dy * dy)) / r;
                    let i = (ny as usize * w + nx as usize) as u32;
                    if t >= 1.0 {
                        let a = t / r;
                        let k = fcos(a * a * 1.5707963705062866).fmul(strength as f64) as f32;
                        // interpolate_rgb(color, p, k): `color + (p − color)·k`, which
                        // is `1 − k` of the way from p to color (k may pass 1).
                        let m = ((1.0 - k) * 65536.0).round() as i32;
                        s.writes.push(cwrite(i, op::BLEND, m as u32, color));
                    }
                    if t > -3.140000104904175 && t < 3.140000104904175 {
                        t = t.abs();
                        let k = ((t.cos() + 1.0) * 0.5) as f32;
                        s.writes.push(cwrite(i, op::BLEND, raster::cov16(k), rim));
                    }
                }
            }
        }));
    }

    /// The picture into `out` (smooth motion: flowed on, `set_view`).
    pub fn present(&mut self) {
        let _t = crate::profile::span("present");
        let flowing = self.shifted && self.view > 0;
        let (w, h) = (self.hi.nw as usize, self.hi.nh as usize);
        let ([p, q], top_rows) = self.top;
        let flow = Flow::new(self.hi, self.view);
        if let Some(rec) = &mut self.rec {
            if flowing {
                let (map, top_rows) = (self.map.clone(), top_rows as u32);
                let (part, jump) = (flow.part, flow.jump);
                rec.pass(Pass::CRemap { src: CUR, dst: STAGE, map, top: [p, q], top_rows, part, jump });
            }
            let pic = if flowing { STAGE } else { CUR };
            return rec.present(Present::Colour { pic, flip: false, black: false });
        }
        if flowing {
            remap(&self.cur, &mut self.stage, w, h, &self.map, [p, q], top_rows, flow);
        }
        let cur = if flowing { &self.stage } else { &self.cur };
        par_bands(self.out.pixels_mut(), w, |y0, band| {
            for (d, s) in band.iter_mut().zip(&cur[y0 * w..]) {
                let b = |v: u16| ((v as u32 + 128) >> 8).min(255);
                *d = b(s[2]) << 16 | b(s[1]) << 8 | b(s[0]);
            }
        });
    }

    /// Draws `p` on the picture (now, or recorded).
    fn paint(&mut self, p: Painter) {
        if let Some(rec) = &mut self.rec {
            return rec.paint(CUR, p);
        }
        paint_now(&mut self.cur, self.hi.nw as usize, &p, &self.pool);
    }
}

/// `src` (`w`×`h`) through `map` into `dst`; the first `top_rows` rows the average
/// of the two `top` positions (the shift's staging: the table's first two pixels,
/// alternating, as the first loop's pointer never advances). With a `flow` part,
/// that part of the way (`Flow`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn remap(
    src: &[Px],
    dst: &mut [Px],
    w: usize,
    h: usize,
    map: &[Pos],
    [p, q]: [Pos; 2],
    top_rows: usize,
    flow: Flow,
) {
    let (a, b) = (sample(src, w, h, p), sample(src, w, h, q));
    let top: Px = core::array::from_fn(|k| ((a[k] as u32 + b[k] as u32 + 1) >> 1) as u16);
    par_bands(dst, w, |y0, band| {
        for (r, row) in band.chunks_mut(w).enumerate() {
            let y = y0 + r;
            if flow.part != 0 {
                for (x, (d, &m)) in row.iter_mut().zip(&map[y * w..][..w]).enumerate() {
                    *d = sample(src, w, h, flow.at(m, [x, y], [w, h], y < top_rows));
                }
                continue;
            }
            if y < top_rows {
                row.fill(top);
                continue;
            }
            for (d, &m) in row.iter_mut().zip(&map[y * w..][..w]) {
                *d = sample(src, w, h, m);
            }
        }
    });
}

/// A colour's channels in 1/256 of a level, for a write.
fn lanes16(c: u32) -> [u32; 4] {
    [0, 8, 16, 24].map(|s| ((c >> s) & 0xff) * 256)
}

fn seg_distance(px: f64, py: f64, x0: f64, y0: f64, x1: f64, y1: f64) -> f64 {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 { (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let (qx, qy) = (x0 + t * dx - px, y0 + t * dy - py);
    (qx * qx + qy * qy).sqrt()
}
