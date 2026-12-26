//! Ambience's enhanced mode (see `wmp::hires`): the surfaces at native size, the
//! original's warp maps interpolated to native pixels (`hires::upsample`: their
//! truncations shape Warp's arms and Bubble's spokes), and the shapes as smooth
//! lines at full precision.
//!
//! Coordinates are memory coordinates (row 0 at the bottom) as everywhere in
//! Ambience; the native surfaces are bottom-up too.

use super::{Ambience, Audio, Geom};
use crate::Rand;
use crate::record::{Pass, Present};
use crate::wmp::hires::{Flow, Hi, Pen, Target, remap, upsample};
use core::f64::consts::PI;

/// A warp map and its parameters (the builders M1..M9, see `draw::Geom`).
#[derive(Clone, Copy, Debug)]
pub(super) enum Map {
    M1(f32, f32),
    M2(f32, f32),
    M3(f32, f32),
    M4(f32, f32),
    M5(f32),
    M6(f32),
    M7(i32, i32),
    M8(f32, f32, i32),
    M9(f32, f32),
}

impl Map {
    /// The original's map (pixel-exact).
    pub fn build(self, g: &Geom) -> Vec<i32> {
        match self {
            Map::M1(a, b) => g.m1(a, b),
            Map::M2(a, b) => g.m2(a, b),
            Map::M3(a, b) => g.m3(a, b),
            Map::M4(a, b) => g.m4(a, b),
            Map::M5(a) => g.m5(a),
            Map::M6(a) => g.m6(a),
            Map::M7(pb, pa) => g.m7(pb, pa),
            Map::M8(a, b, n) => g.m8(a, b, n),
            Map::M9(a, b) => g.m9(a, b),
        }
    }
}

/// A pixel index as a point (its centre).
fn c(v: i32) -> f64 {
    v as f64 + 0.5
}

impl Ambience {
    pub(super) fn pen(&mut self) -> Pen<'_> {
        let px = match &mut self.rec {
            Some(rec) => Target::Rec(rec),
            None => Target::Px(&mut self.a.px),
        };
        Pen { hi: self.hi.expect("enhanced"), w: self.g.w, h: self.g.h, px }
    }

    /// The picture all `c`.
    pub(super) fn fill(&mut self, c: u8) {
        match &mut self.rec {
            Some(rec) => rec.pass(Pass::Fill(c)),
            None => self.a.fill(c),
        }
    }

    /// The geometry sizes that set a scale are taken from: the reference one when
    /// enhanced, else the surface's.
    pub(super) fn sg(&self) -> Geom {
        if self.hi.is_some() { self.reference } else { self.g }
    }

    pub(super) fn set_map(&mut self, i: usize, m: Map) {
        let _t = crate::profile::span("map build");
        match self.hi {
            Some(hi) => {
                // The original's map on the logical surface (scales from the
                // reference size, see `Geom::sw`), interpolated to native pixels.
                self.fmaps[i] = crate::record::Map::new(upsample(hi, self.g.w, self.g.h, &m.build(&self.g)));
            }
            None => self.maps[i] = m.build(&self.g),
        }
    }

    // --- surface steps --------------------------------------------------------

    pub(super) fn put(&mut self, x: i32, y: i32, col: u8) {
        if self.hi.is_some() {
            self.pen().cell(x, y, col);
        } else {
            self.a.put(x, y, col);
        }
    }

    pub(super) fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, col: u8) {
        if self.hi.is_some() {
            self.pen().line_px(x0, y0, x1, y1, col);
        } else {
            self.a.line(x0, y0, x1, y1, col);
        }
    }

    pub(super) fn frame(&mut self, col: u8) {
        if self.hi.is_some() {
            self.pen().edges(true, true, col);
        } else {
            self.a.frame(col);
        }
    }

    pub(super) fn border_lut(&mut self, lut: &[u8; 256]) {
        if self.hi.is_some() {
            self.pen().edges_lut(lut);
        } else {
            self.a.border_lut(lut);
        }
    }

    /// Enhanced warp, A into B then swap.
    pub(super) fn warp_hi(&mut self, m: usize, hi: Hi) {
        self.flow_map = Some(m);
        if let Some(rec) = &mut self.rec {
            return rec.pass(Pass::Remap { map: self.fmaps[m].clone(), old: None, view: None });
        }
        remap(hi, &self.a.px, &mut self.b.px, &self.fmaps[m], None, None);
        self.swap();
    }

    /// Enhanced blur, A into B then swap; the edges repeat.
    pub(super) fn blur_hi(&mut self, hi: Hi) {
        if let Some(rec) = &mut self.rec {
            return rec.pass(self.blur.pass(hi, &self.ring, false));
        }
        self.blur.run(hi, &self.a.px, &mut self.b.px, &self.ring, false);
        self.swap();
    }

    // --- shapes ---------------------------------------------------------------

    /// `scope` at full precision: the 256 samples spread from `x0` to `x1`.
    pub(super) fn scope_hi(&mut self, y: i32, x0: i32, x1: i32, amp: i32, col: u8, wave: &[u8; 1024]) {
        let base = (y - (amp >> 1)) as f64 + 0.5;
        let span = (x1 - x0) as f64;
        let pt = |i: usize| (c(x0) + i as f64 / 256.0 * span, wave[i] as f64 * amp as f64 / 256.0 + base);
        let mut pen = self.pen();
        let mut p = pt(0);
        for i in 1..256 {
            let q = pt(i);
            pen.line(p.0, p.1, q.0, q.1, col, false);
            p = q;
        }
    }

    /// `polar` at full precision.
    pub(super) fn polar_hi(&mut self, a: &Audio, amp: i32, base: i32, cbase: u8, ctop: u8, spokes: bool) {
        let (cx, cy) = (c(self.g.cx), c(self.g.cy));
        let ar = (amp - base) as f64;
        let cr = (ctop as i32 - cbase as i32 + 1) as f64;
        let mut pen = self.pen();
        let mut dot = true;
        for i in 1..256 {
            let th = i as f64 / 256.0 * PI;
            let (sn, cs) = th.sin_cos();
            for (ch, sign) in [(0, 1.0), (1, -1.0)] {
                let frac = a.wave[ch][i - 1] as f64 / 256.0;
                let col = cbase.wrapping_add((cr * frac) as i32 as u8);
                let rad = ar * frac + base as f64;
                let (x, y) = (cx + cs * rad, cy + sign * sn * rad);
                if dot && !spokes {
                    pen.dot(x, y, col);
                } else {
                    pen.line(cx, cy, x, y, col, true);
                }
            }
            dot = !dot;
        }
    }

    /// `curve` at full precision.
    pub(super) fn curve_hi(&mut self, a: &Audio, big_r: i32, off: i32, c0: u8, c1: u8) {
        let (cx, cy) = (c(self.g.cx), c(self.g.cy));
        let span = c1.wrapping_sub(c0) as f64;
        let mut pen = self.pen();
        let mut prev = [(0.0, 0.0); 2];
        for i in 1..256 {
            let th = i as f64 / 256.0 * PI;
            let (sn, cs) = th.sin_cos();
            for (ch, sign) in [(0, 1.0), (1, -1.0)] {
                let frac = a.wave[ch][i - 1] as f64 / 256.0;
                let rad = big_r as f64 * frac + off as f64;
                let p = (cx + cs * rad, cy + sign * sn * rad);
                if i != 1 {
                    let col = c0.wrapping_add((span * frac) as i32 as u8);
                    pen.line(prev[ch].0, prev[ch].1, p.0, p.1, col, true);
                }
                prev[ch] = p;
            }
        }
    }

    /// `drip` at full precision, between points.
    pub(super) fn drip_hi(&mut self, (x0, y0): (f64, f64), (x1, y1): (f64, f64), amp: i32, col: u8, wave: &[u8; 1024]) {
        let (dx, dy) = (x1 - x0, y1 - y0);
        let th = dy.atan2(dx) + PI / 2.0;
        let (s, cs) = th.sin_cos();
        let level = |v: u8| v as f64 / 255.0 * amp as f64 - (amp >> 1) as f64;
        let pt = |i: usize| {
            let (v, t) = (level(wave[i]), i as f64 / 256.0);
            (x0 + cs * v + dx * t, y0 + s * v + dy * t)
        };
        let mut pen = self.pen();
        let mut p = pt(0);
        for i in 1..256 {
            let q = pt(i);
            pen.line(p.0, p.1, q.0, q.1, col, true);
            p = q;
        }
    }

    /// `fan` at full precision.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn fan_hi(&mut self, ang: f64, len: f64, cx: f64, cy: f64, amp: i32, col: u8, wave: &[u8; 1024]) {
        let half = len * 0.5;
        let p0 = (cx + ang.cos() * half, cy + ang.sin() * half);
        let p1 = (cx - ang.cos() * half, cy - ang.sin() * half);
        self.drip_hi(p0, p1, amp, col, wave);
    }

    /// `sparks` with the original's `rand()` calls (as many, from the reference size),
    /// spread over the logical surface.
    pub(super) fn sparks_hi(&mut self, q: f64) {
        let (s, g) = (self.reference, self.g);
        let n = ((s.w * s.h) as f64 * q) as i32;
        let (fx, fy) = (g.w as f64 / s.w as f64, g.h as f64 / s.h as f64);
        for _ in 0..n {
            let dx = self.rng.rand() % (s.w - 2) - s.cx;
            let dy = self.rng.rand() % (s.h - 2) - s.cy;
            let rx = self.rng.rand() % 10;
            let x = g.cx + ((rx as f64 * 0.1 * dx as f64).trunc() * fx).round() as i32;
            let ry = self.rng.rand() % 10;
            let y = g.cy + ((ry as f64 * 0.1 * dy as f64).trunc() * fy).round() as i32;
            let mut pen = self.pen();
            for (px, py) in [(x - 1, y), (x, y - 1), (x, y + 1), (x + 1, y)] {
                pen.cell(px, py, 0xb4);
            }
            pen.cell(x, y, 0xfe);
        }
    }

    /// Presents the native picture (bottom-up) through the palette; smooth motion's
    /// renders between frames `view`/256 of a frame on along the latest warp, made in
    /// the scratch surface (written whole before it is next read).
    pub(super) fn present_hi(&mut self, fill: bool, hi: Hi, view: u32) {
        let rgb = |e: [u8; 3]| (e[0] as u32) << 16 | (e[1] as u32) << 8 | e[2] as u32;
        let lut: [u32; 256] = core::array::from_fn(|i| rgb(self.pal[i]));
        // A map of other surfaces (made again since, while paused) is not shown.
        let fits = |m: &usize| self.fmaps.get(*m).is_some_and(|f| f.len() == (hi.nw * hi.nh) as usize);
        let flow = self.flow_map.filter(|m| view > 0 && !fill && fits(m)).map(|m| (m, Flow::new(hi, view)));
        let fill = fill.then_some(lut[1]);
        if let Some(rec) = &mut self.rec {
            if let Some((m, f)) = flow {
                let view = Some([f.part as i32, f.jump]);
                rec.pass(Pass::Remap { map: self.fmaps[m].clone(), old: None, view });
            }
            return rec.present(Present::Indexed { lut: Box::new(lut), fill, flip: true, view: flow.is_some() });
        }
        if let Some((m, f)) = flow {
            remap(hi, &self.a.px, &mut self.b.px, &self.fmaps[m], None, Some(f));
        }
        let px = if flow.is_some() { &self.b.px } else { &self.a.px };
        crate::wmp::hires::present_indexed(px, hi.nw as usize, true, &lut, fill, self.out.pixels_mut());
    }
}
