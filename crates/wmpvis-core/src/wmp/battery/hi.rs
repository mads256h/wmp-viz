//! Battery's enhanced mode (see `wmp::hires`): its engine's surfaces at native size,
//! and the effects that need more than the shared pen.

use super::engine::Engine;
use crate::raster::Canvas;
use crate::record::{Map, Pass};
pub(super) use crate::wmp::hires::Hi;
use crate::wmp::hires::{Flow, Pen, Target, remap};

impl Engine {
    fn hi(&self) -> Hi {
        self.hi.expect("enhanced")
    }

    /// Drawing on the picture in logical coordinates.
    pub fn pen(&mut self) -> Pen<'_> {
        let hi = self.hi();
        let px = match &mut self.rec {
            Some(rec) => Target::Rec(rec),
            None => Target::Px(&mut self.a),
        };
        Pen { hi, w: self.w, h: self.h, px }
    }

    /// Pixel `(x, y)`'s whole square.
    pub fn hi_cell(&mut self, x: i32, y: i32, c: u8) {
        self.pen().cell(x, y, c);
    }

    /// A dot at a point, as large as a logical pixel (in area).
    pub fn hi_dot(&mut self, x: f64, y: f64, c: u8) {
        self.pen().dot(x, y, c);
    }

    /// A line between points; with `clamp` the ends are kept on the surface first
    /// (0x4b8c2bc1's clamp to the edge pixels).
    pub fn hi_line(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c: u8, clamp: bool) {
        self.pen().line(x0, y0, x1, y1, c, clamp);
    }

    /// The four border lines (the edge pixels all round).
    pub fn hi_border(&mut self, c: u8) {
        self.pen().edges(true, true, c);
    }

    /// CWaveEdge: `top` along the top edge (left to right) and down the left, `bottom`
    /// along the bottom and down the right, read at each native pixel's logical
    /// position, between samples.
    pub fn hi_wave_edge(&mut self, top: &[u8; 1024], bottom: &[u8; 1024]) {
        let hi = self.hi();
        let (w, h) = (self.w, self.h);
        let at = |s: &[u8; 1024], p: f64| {
            let p = p.max(0.0);
            let i = p.floor() as usize;
            let f = (p - i as f64) as f32;
            let (a, b) = (s[i % 1024] as f32, s[(i + 1) % 1024] as f32);
            ((a + (b - a) * f + 0.5) as u32).min(255)
        };
        let mut pen = self.pen();
        let mut b = pen.bytes();
        let (kx, ky) = (hi.kx, hi.ky);
        let cover = |n: i32, a: f64, z: f64| ((z.min(n as f64 + 1.0) - a.max(n as f64)).clamp(0.0, 1.0)) as f32;
        let rows = ky.ceil() as i32;
        let cols = kx.ceil() as i32;
        for x in 0..hi.nw {
            let p = hi.lx(x).min((w - 2) as f64);
            let (t, u) = (at(top, p), at(bottom, p));
            for j in 0..rows {
                b.blend(x, j, t, cover(j, 0.0, ky));
                let y = hi.nh - 1 - j;
                b.blend(x, y, u, cover(y, hi.nh as f64 - ky, hi.nh as f64));
            }
        }
        for y in 0..hi.nh {
            let p = hi.ly(y).min((h - 2) as f64);
            let (l, r) = (at(top, p), at(bottom, p));
            for j in 0..cols {
                b.blend(j, y, l, cover(j, 0.0, kx));
                let x = hi.nw - 1 - j;
                b.blend(x, y, r, cover(x, hi.nw as f64 - kx, hi.nw as f64));
            }
        }
    }

    /// 0x4b8c2c43 at full precision: `n` steps from (x0, y0) to (x1, y1) round the
    /// pivot (px, py), all points. The original's angle for a vertical offset (0) is
    /// not kept: such arcs turn the right way.
    #[allow(clippy::too_many_arguments)]
    pub fn hi_arc(
        &mut self,
        (x0, y0): (f64, f64),
        (x1, y1): (f64, f64),
        (px, py): (f64, f64),
        n: i32,
        c0: u8,
        c1: u8,
        lines: bool,
        mode: u8,
    ) {
        use core::f64::consts::{PI, TAU};
        if n <= 0 {
            return;
        }
        let nf = n as f64;
        let cstep = (c1 as i32 - c0 as i32) as f64 / nf;
        let (dx0, dy0, dx1, dy1) = (x0 - px, y0 - py, x1 - px, y1 - py);
        let r0 = (dx0 * dx0 + dy0 * dy0).sqrt();
        let r1 = (dx1 * dx1 + dy1 * dy1).sqrt();
        let dr = r1 - r0;
        let angle = |dx: f64, dy: f64| {
            let a = dy.atan2(dx);
            if a < 0.0 { a + TAU } else { a }
        };
        let a0 = angle(dx0, dy0);
        let mut d = angle(dx1, dy1) - a0;
        let wrap = match mode {
            1 => true,
            2 => false,
            4 => d < PI,
            _ => d >= PI,
        };
        if wrap {
            d = -(TAU - d);
        }
        let (astep, tstep) = (d / nf, PI / (nf + nf));
        let (mut lx, mut ly) = (x0, y0);
        for i in 0..n {
            let (t, a) = (i as f64 * tstep, a0 + i as f64 * astep);
            let c = (c0 as f64 + i as f64 * cstep) as i32 as u8;
            let rad = t.sin() * dr + r0;
            let (x, y) = (a.cos() * rad + px, a.sin() * rad + py);
            if lines {
                self.pen().line(lx, ly, x, y, c, true);
                (lx, ly) = (x, y);
            } else {
                self.pen().dot(x, y, c);
            }
        }
    }

    /// The blur at native size, wrapping round the edges as the original does.
    pub fn hi_blur(&mut self, ring: &[u8; 0x500]) {
        let hi = self.hi();
        if let Some(rec) = &mut self.rec {
            return rec.pass(self.blur.pass(hi, ring, true));
        }
        core::mem::swap(&mut self.a, &mut self.b);
        self.blur.run(hi, &self.b, &mut self.a, ring, true);
    }

    /// The movement at native size (see `hires::remap`).
    pub fn hi_remap(&mut self, map: &Map, old: Option<(&Map, u32)>) {
        let old = old.map(|(m, t)| (m.clone(), t));
        self.flow = Some((map.clone(), old.clone()));
        if let Some(rec) = &mut self.rec {
            return rec.pass(Pass::Remap { map: map.clone(), old, view: None });
        }
        core::mem::swap(&mut self.a, &mut self.b);
        remap(self.hi(), &self.b, &mut self.a, map, old.as_ref().map(|(m, t)| (m.as_slice(), *t)), None);
    }

    /// Smooth motion: the picture `view`/256 of a frame on along the latest frame's
    /// movement, into the scratch surface (written whole before it is next read);
    /// whether there was one.
    pub fn hi_view(&mut self, view: u32) -> bool {
        let Some((map, old)) = self.flow.clone().filter(|_| view > 0) else { return false };
        // A map of other surfaces (made again since, while paused) is not shown.
        let n = (self.hi().nw * self.hi().nh) as usize;
        if map.len() != n || old.as_ref().is_some_and(|(m, _)| m.len() != n) {
            return false;
        }
        let f = Flow::new(self.hi(), view);
        if let Some(rec) = &mut self.rec {
            rec.pass(Pass::Remap { map, old, view: Some([f.part as i32, f.jump]) });
            return true;
        }
        remap(self.hi(), &self.a, &mut self.b, &map, old.as_ref().map(|(m, t)| (m.as_slice(), *t)), Some(f));
        true
    }
}
