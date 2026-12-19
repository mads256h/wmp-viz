//! Movement shifts: a per-pixel source map built from each class's displacement
//! function (vtable +0x20), applied once a frame by the preset's holder
//! (0x4b8c016f).

use super::engine::Engine;
use crate::x87::{fcos, fpatan, fsin, fsin_fcos, ftol};
use crate::{MsvcRand, Rand};

/// 9.999999747378752e-05: what a zero ring or tile width becomes.
const TINY: f64 = 9.999999747378752e-05;
/// π and 2π as f32, stored as doubles.
const PI_D: f64 = 3.1415927410125732;
const TAU_D: f64 = 6.2831854820251465;
/// The literal 6.28 (0x4b78bd08) that Starburst and Swirl use for 2π.
#[allow(clippy::approx_constant)]
const SIX_28: f64 = 6.28;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    /// `CLinearShift` (vtable 0x4b8c5a04).
    Linear,
    /// `CRingSpinShift` (vtable 0x4b8c5d98).
    RingSpin,
    /// `CStretchShift` (vtable 0x4b8c5f10).
    Stretch,
    /// `CTileShift` (vtable 0x4b8c605c).
    Tile,
    /// `CStarburstShift` (vtable 0x4b8c65d8).
    Starburst,
    /// `CSwirlShift` (vtable 0x4b8c67a8).
    Swirl,
    /// `CTwirlocity` (vtable 0x4b8c6974).
    Twirlocity,
    /// `CShiitake` (vtable 0x4b8c6ad4).
    Shiitake,
}

impl Kind {
    pub fn from_class(class: &str) -> Option<Self> {
        Some(match class {
            "CLinearShift" => Kind::Linear,
            "CRingSpinShift" => Kind::RingSpin,
            "CStretchShift" => Kind::Stretch,
            "CTileShift" => Kind::Tile,
            "CStarburstShift" => Kind::Starburst,
            "CSwirlShift" => Kind::Swirl,
            "CTwirlocity" => Kind::Twirlocity,
            "CShiitake" => Kind::Shiitake,
            _ => return None,
        })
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
    /// The base positions of the rows built so far, for [`MapCache`].
    rec: Vec<(i32, i32)>,
}

/// What a movement's base positions depend on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MapKey {
    kind: Kind,
    params: [u64; 8],
    w: i32,
    h: i32,
}

/// Each pixel's source before Swirl's `rand()` jitter and the bounds check, by
/// movement class, parameters and size. The expensive part of a build (the x87
/// trigonometry) is deterministic, so a cached build makes the same `rand()` calls
/// and gives the same map; it only skips recomputing it. (Not in the original.)
#[derive(Default)]
pub(super) struct MapCache {
    entries: Vec<(MapKey, Vec<(i32, i32)>)>,
}

impl MapCache {
    fn get(&self, key: &MapKey) -> Option<&[(i32, i32)]> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_slice())
    }

    pub fn contains(&self, key: &MapKey) -> bool {
        self.get(key).is_some()
    }

    pub fn insert(&mut self, key: MapKey, base: Vec<(i32, i32)>) {
        if !self.contains(&key) {
            self.entries.push((key, base));
        }
    }
}

impl Movement {
    pub fn new(kind: Kind) -> Self {
        // CRingSpinShift's and CStretchShift's ctors clear +0x11c; CTileShift's sets
        // its flags to 1.
        let keep_oob = !matches!(kind, Kind::RingSpin | Kind::Stretch);
        Self {
            kind,
            params: [0.0; 8],
            flags: if kind == Kind::Tile { 1 } else { 0 },
            w: 0,
            h: 0,
            cx: 0,
            cy: 0,
            map: Vec::new(),
            built: false,
            row: 0,
            keep_oob,
            oob: (0, 0),
            rec: Vec::new(),
        }
    }

    /// A movement of `kind` with `params` at `w`×`h`, for building base maps ahead.
    pub fn sized(kind: Kind, params: [f64; 8], w: i32, h: i32) -> Self {
        let mut m = Self::new(kind);
        m.params = params;
        m.resize(w, h);
        m
    }

    pub fn key(&self) -> MapKey {
        MapKey { kind: self.kind, params: self.params.map(f64::to_bits), w: self.w, h: self.h }
    }

    pub fn key_for(kind: Kind, params: [f64; 8], w: i32, h: i32) -> MapKey {
        MapKey { kind, params: params.map(f64::to_bits), w, h }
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
    pub fn apply(&mut self, e: &mut Engine, rng: &mut MsvcRand, cache: &mut MapCache) {
        if (e.w, e.h) != (self.w, self.h) {
            self.resize(e.w, e.h);
        }
        if self.map.is_empty() {
            return;
        }
        if !self.built && self.row == 0 {
            let key = self.key();
            if let Some(base) = cache.get(&key) {
                for (i, &b) in base.iter().enumerate() {
                    let (x, y) = (i as i32 % self.w, i as i32 / self.w);
                    let (sx, sy) = self.jitter(x, y, b, rng);
                    self.store(x, y, sx, sy);
                }
                self.row = self.h;
                self.built = true;
            }
        }
        while !self.built {
            self.build_rows(rng);
            if self.built {
                cache.insert(self.key(), core::mem::take(&mut self.rec));
            }
        }
        core::mem::swap(&mut e.a, &mut e.b);
        for (d, &m) in e.a.iter_mut().zip(&self.map) {
            *d = e.b[m as usize];
        }
    }

    /// 0x4b8bf605: up to three rows of the map.
    fn build_rows(&mut self, rng: &mut MsvcRand) {
        if self.row == 0 {
            self.rec.clear();
        }
        for _ in 0..3 {
            let y = self.row;
            for x in 0..self.w {
                let b = self.base(x, y);
                self.rec.push(b);
                let (sx, sy) = self.jitter(x, y, b, rng);
                self.store(x, y, sx, sy);
            }
            self.row += 1;
            if self.row >= self.h {
                self.built = true;
                return;
            }
        }
    }

    /// Base positions only (no jitter, no map), up to `rows` rows; true when done.
    pub fn build_base_rows(&mut self, rows: usize) -> bool {
        for _ in 0..rows {
            if self.row >= self.h {
                break;
            }
            let y = self.row;
            for x in 0..self.w {
                let b = self.base(x, y);
                self.rec.push(b);
            }
            self.row += 1;
        }
        self.row >= self.h
    }

    pub fn take_base(&mut self) -> Vec<(i32, i32)> {
        core::mem::take(&mut self.rec)
    }

    /// The bounds check of 0x4b8bf605 and the store of 0x4b8bf515: each axis that
    /// leaves the surface keeps the pixel's own coordinate or takes +0x120/+0x124.
    fn store(&mut self, x: i32, y: i32, mut sx: i32, mut sy: i32) {
        if sx < 0 || sx >= self.w {
            sx = if self.keep_oob { x } else { self.oob.0 };
        }
        if sy < 0 || sy >= self.h {
            sy = if self.keep_oob { y } else { self.oob.1 };
        }
        self.map[(self.w * y + x) as usize] = self.w * sy + sx;
    }

    /// The end of `CSwirlShift`'s displacement: a random ±2 jitter, away from the
    /// centre or towards it. `rand()` is called for every pixel. Other classes have
    /// none.
    fn jitter(&self, x: i32, y: i32, (sx, sy): (i32, i32), rng: &mut MsvcRand) -> (i32, i32) {
        if self.kind != Kind::Swirl {
            return (sx, sy);
        }
        let d = rng.rand() % 4 - 2;
        let sy = sy + if y < self.cy { -d } else { d };
        let sx = sx + if x < self.cx { -d } else { d };
        (sx, sy)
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
        let (sin, cos) = fsin_fcos(theta);
        let y = ftol(sin.fmul(r));
        let x = ftol(cos.fmul(r));
        ((self.w - self.cx) - x, (self.h - self.cy) - y)
    }

    /// Vtable +0x20: where pixel (x, y) takes its colour from, before
    /// [`Movement::jitter`].
    fn base(&self, x: i32, y: i32) -> (i32, i32) {
        let p = &self.params;
        match self.kind {
            // 0x4b8c5a6e: a constant offset.
            Kind::Linear => (x + ftol(p[0]), y + ftol(p[1])),
            Kind::RingSpin => {
                // 0x4b8c5e1d: rotate by dbl1; within each ring of width
                // d = (h / 2) · dbl2, pull inwards by (r mod d)² / d.
                let (theta, r) = self.polar(x, y);
                let mut d = (self.h >> 1) as f64 * p[1];
                if d == 0.0 {
                    d = TINY;
                }
                let inv = 1.0 / d;
                let i = ftol(inv * r);
                let fr = r - i as f64 * d;
                let r = r - inv * fr * fr;
                self.cartesian(theta + p[0], r)
            }
            Kind::Stretch => {
                // 0x4b8c5f86: q = r / (w / 2); pull in by n·q³, rotate by q·dbl1.
                let (theta, r) = self.polar(x, y);
                let n = ftol(self.h as f64 * p[1]);
                let q = if self.w < 2 { 0.0 } else { r / (self.w >> 1) as f64 };
                let r = r - n as f64 * q * q * q;
                self.cartesian(q * p[0] + theta, r)
            }
            Kind::Tile => {
                // 0x4b8c60b1: each axis, within tiles of t = h · dbl1, pulled towards
                // the tile's start by (f/t)³ · f.
                let mut t = self.h as f64 * p[0];
                if t == 0.0 {
                    t = TINY;
                }
                let inv = 1.0 / t;
                let pull = |c: i32| {
                    let fr = c as f64 - ftol(inv * c as f64) as f64 * t;
                    let v = inv * fr;
                    c - ftol(v * v * v * fr)
                };
                let ny = pull(y);
                (pull(x), ny)
            }
            Kind::Starburst => {
                // 0x4b8c667d: q = r / (w / 2), and n = h · dbl2. dbl4 == 0: push out by
                // n·(q·sin(k·θ))³ with k = dbl3 lobes; else alternate sectors of
                // 2π/dbl3 push out and pull in by n·q³. Rotate by q·dbl1 (the
                // sine-scaled q in the first case).
                let (theta, r) = self.polar(x, y);
                let n = ftol(self.h as f64 * p[1]) as f64;
                let mut q = r / (self.w >> 1) as f64;
                let r = if p[3] == 0.0 {
                    let k = ftol(p[2]) as f64;
                    q = fsin(k * theta).fmul(q);
                    n * q * q * q + r
                } else {
                    // dbl3 == 0 is replaced by 1 in the object (not reached by the presets).
                    let lobes = if p[2] == 0.0 { 1.0 } else { p[2] };
                    if ftol(theta / (SIX_28 / lobes)) % 2 != 0 { n * q * q * q + r } else { r - n * q * q * q }
                };
                self.cartesian(q * p[0] + theta, r)
            }
            Kind::Swirl => {
                // 0x4b8c683d: offset by a sine/cosine of the other coordinate, then a
                // wavy rotation (then the jitter).
                let nx = x + ftol(fsin(p[2] * SIX_28 / self.h as f64 * y as f64).fmul(p[1]));
                let ny = y + ftol(fcos(p[2] * SIX_28 / self.w as f64 * x as f64).fmul(p[1]));
                let (theta, r) = self.polar(nx, ny);
                let theta = theta + p[0];
                let r = r - fsin(theta * p[2]).fmul(p[1]);
                self.cartesian(theta, r)
            }
            Kind::Twirlocity => {
                // 0x4b8c69f0: rotate by dbl2·cos(π·dbl1·v), v = r/(h/2) (dbl3 == 0)
                // or (h/2)/r.
                let (theta, r) = self.polar(x, y);
                let s = self.h as f64 * 0.5;
                let v = if p[2] == 0.0 {
                    if s != 0.0 { r / s } else { 0.0 }
                } else if r != 0.0 {
                    s / r
                } else {
                    0.0
                };
                let theta = fcos(v * PI_D * p[0]).fmul(p[1]) + theta;
                self.cartesian(theta, r)
            }
            Kind::Shiitake => {
                // 0x4b8c6bf9: r' = r + dbl1, u = 2π·r'/cy; rotate by
                // dbl2·cos(u·dbl4) + u·dbl3.
                let (theta, r) = self.polar(x, y);
                let r = r + p[0];
                let u = if self.cy != 0 { TAU_D * r / self.cy as f64 } else { r };
                let theta = fcos(u * p[3]).fmul(p[1]) + theta + u * p[2];
                self.cartesian(theta, r)
            }
        }
    }
}
