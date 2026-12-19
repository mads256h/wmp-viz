//! Movement shifts: a per-pixel source map built from each class's displacement
//! function (vtable +0x20), applied once a frame by the preset's holder
//! (0x4b8c016f).

use super::engine::Engine;
use crate::x87::{fcos, fpatan, fsin, ftol};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    /// `CRingSpinShift` (vtable 0x4b8c5d98).
    RingSpin,
}

impl Kind {
    pub fn from_class(class: &str) -> Option<Self> {
        match class {
            "CRingSpinShift" => Some(Kind::RingSpin),
            _ => None,
        }
    }
}

/// The shift base (ctor 0x4b8bfef4) with one class's displacement.
pub(super) struct Movement {
    pub kind: Kind,
    /// +8..+0x48: `dbl1`..`dbl8`.
    pub params: [f64; 8],
    /// +0xa8: effects sharing a bit are skipped while this is the movement.
    pub flags: u32,
    /// +0xb0, +0xb4, +0xb8, +0xbc.
    w: i32,
    h: i32,
    cx: i32,
    cy: i32,
    /// +0xc0: the source pixel of each pixel.
    map: Vec<i32>,
    /// +0x114.
    built: bool,
    /// +0x118: the next row to build.
    row: i32,
    /// +0x11c: an off-surface coordinate stays where it was (else +0x120/+0x124).
    keep_oob: bool,
    /// +0x120, +0x124.
    oob: (i32, i32),
}

impl Movement {
    pub fn new(kind: Kind) -> Self {
        // CRingSpinShift's ctor (0x4b8c5d48) clears +0x11c.
        let keep_oob = !matches!(kind, Kind::RingSpin);
        Self {
            kind,
            params: [0.0; 8],
            flags: 0,
            w: 0,
            h: 0,
            cx: 0,
            cy: 0,
            map: Vec::new(),
            built: false,
            row: 0,
            keep_oob,
            oob: (0, 0),
        }
    }

    /// Vtable +8 (0x4b8bf7ca), after new parameters: rebuild the map.
    pub fn params_changed(&mut self) {
        self.row = 0;
        self.built = false;
    }

    /// 0x4b8bffcb: a new size; the map is cleared and rebuilt.
    fn resize(&mut self, w: i32, h: i32) {
        self.map = vec![0; (w * h).max(0) as usize];
        self.w = w;
        self.h = h;
        self.cx = w >> 1;
        self.cy = h >> 1;
        self.params_changed();
    }

    /// 0x4b8bf73e then the copy in 0x4b8c016f: build the map if needed, swap the
    /// surfaces and pull every pixel of the picture from the scratch surface.
    pub fn apply(&mut self, e: &mut Engine) {
        if (e.w, e.h) != (self.w, self.h) {
            self.resize(e.w, e.h);
        }
        if self.map.is_empty() {
            return;
        }
        while !self.built {
            self.build_rows();
        }
        core::mem::swap(&mut e.a, &mut e.b);
        for (d, &m) in e.a.iter_mut().zip(&self.map) {
            *d = e.b[m as usize];
        }
    }

    /// 0x4b8bf605: up to three rows of the map.
    fn build_rows(&mut self) {
        for _ in 0..3 {
            let y = self.row;
            for x in 0..self.w {
                let (mut sx, mut sy) = self.displace(x, y);
                if sx < 0 || sx >= self.w {
                    sx = if self.keep_oob { x } else { self.oob.0 };
                }
                if sy < 0 || sy >= self.h {
                    sy = if self.keep_oob { y } else { self.oob.1 };
                }
                self.map[(self.w * y + x) as usize] = self.w * sy + sx;
            }
            self.row += 1;
            if self.row >= self.h {
                self.built = true;
                return;
            }
        }
    }

    /// 0x4b8bf7de: the angle and distance of (x, y) seen from the centre.
    fn polar(&self, x: i32, y: i32) -> (f64, f64) {
        let (dx, dy) = (self.cx - x, self.cy - y);
        let theta = fpatan(dy as f64, dx as f64).to_f64();
        let r = ((dy * dy + dx * dx) as f64).sqrt();
        (theta, r)
    }

    /// 0x4b8bf82b: back to a pixel, mirrored through the centre.
    fn cartesian(&self, theta: f64, r: f64) -> (i32, i32) {
        let y = ftol(fsin(theta).fmul(r));
        let x = ftol(fcos(theta).fmul(r));
        ((self.w - self.cx) - x, (self.h - self.cy) - y)
    }

    /// Vtable +0x20: where pixel (x, y) takes its colour from.
    fn displace(&self, x: i32, y: i32) -> (i32, i32) {
        match self.kind {
            Kind::RingSpin => {
                // 0x4b8c5e1d: rotate by dbl1; within each ring of width
                // d = (h / 2) · dbl2, pull inwards by (r mod d)² / d.
                let (theta, r) = self.polar(x, y);
                let mut d = (self.h >> 1) as f64 * self.params[1];
                if d == 0.0 {
                    d = 9.999999747378752e-05;
                }
                let inv = 1.0 / d;
                let i = ftol(inv * r);
                let fr = r - i as f64 * d;
                let r = r - inv * fr * fr;
                self.cartesian(theta + self.params[0], r)
            }
        }
    }
}
