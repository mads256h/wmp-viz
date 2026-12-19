//! Movement shifts: a per-pixel source map built from each class's displacement
//! function (vtable +0x20), applied once a frame by the preset's holder
//! (0x4b8c016f). Randomization builds the next movement's map a few rows a frame
//! and, with transitions on, 18 maps that walk each pixel's source from the old
//! map to the new one.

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
/// 0.6369426751592356 (0x4b78bd00, 2/3.14): CTrigShift's and CTrigStretchShift's scale.
const TWO_OVER_PI: f64 = 0.6369426751592356;
/// The `1/32767` (f32 3.051851e-05) every randomizer scales `rand()` by.
const RK: f64 = 3.0518509447574615e-05;
/// The number of transition maps (+0xc4..+0x10c).
pub(super) const STEPS: i32 = 18;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    /// `CLinearShift` (vtable 0x4b8c5a04).
    Linear,
    /// `CThingusShift` (vtable 0x4b8c5ae0).
    Thingus,
    /// `CZoomShift` (vtable 0x4b8c5c20).
    Zoom,
    /// `CRingSpinShift` (vtable 0x4b8c5d98).
    RingSpin,
    /// `CStretchShift` (vtable 0x4b8c5f10).
    Stretch,
    /// `CTileShift` (vtable 0x4b8c605c).
    Tile,
    /// `CTrigShift` (vtable 0x4b8c61a4).
    Trig,
    /// `CSinShimmerShift` (vtable 0x4b8c6370).
    SinShimmer,
    /// `CEdgeFalloffShift` (vtable 0x4b8c6498).
    EdgeFalloff,
    /// `CStarburstShift` (vtable 0x4b8c65d8).
    Starburst,
    /// `CSwirlShift` (vtable 0x4b8c67a8).
    Swirl,
    /// `CTrigStretchShift` (vtable 0x4b8c6cd0).
    TrigStretch,
    /// `CTwirlocity` (vtable 0x4b8c6974).
    Twirlocity,
    /// `CShiitake` (vtable 0x4b8c6ad4).
    Shiitake,
}

impl Kind {
    /// The engine's movement list (E+0x28) in creation order: `CLinearShift` twice.
    pub const ENGINE: [Kind; 15] = [
        Kind::Linear,
        Kind::Linear,
        Kind::Thingus,
        Kind::Zoom,
        Kind::RingSpin,
        Kind::Stretch,
        Kind::Tile,
        Kind::Trig,
        Kind::SinShimmer,
        Kind::EdgeFalloff,
        Kind::Starburst,
        Kind::Swirl,
        Kind::TrigStretch,
        Kind::Twirlocity,
        Kind::Shiitake,
    ];

    pub fn from_class(class: &str) -> Option<Self> {
        Some(match class {
            "CLinearShift" => Kind::Linear,
            "CThingusShift" => Kind::Thingus,
            "CZoomShift" => Kind::Zoom,
            "CRingSpinShift" => Kind::RingSpin,
            "CStretchShift" => Kind::Stretch,
            "CTileShift" => Kind::Tile,
            "CTrigShift" => Kind::Trig,
            "CSinShimmerShift" => Kind::SinShimmer,
            "CEdgeFalloffShift" => Kind::EdgeFalloff,
            "CStarburstShift" => Kind::Starburst,
            "CSwirlShift" => Kind::Swirl,
            "CTrigStretchShift" => Kind::TrigStretch,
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
    /// +0xc0: the source pixel of each pixel; empty when freed.
    map: Vec<i32>,
    /// +0xc4..: the transition maps, empty when freed.
    trans: Vec<Vec<i32>>,
    /// +0x10c: the transition map in use; `STEPS` when there is none.
    step: i32,
    /// +0x110: frames left on this transition step (15 at first).
    hold: i32,
    /// +0x114.
    built: bool,
    /// +0x118: the next row to build.
    row: i32,
    /// +0x11c: an off-surface coordinate stays where it was (else +0x120/+0x124).
    keep_oob: bool,
    /// +0x120, +0x124.
    oob: (i32, i32),
    /// +0x128: the movement this one transitions from (an index into
    /// [`Movements::list`]).
    prev: Option<usize>,
    /// The parameters are a stock preset's, so the base map may be cached.
    cacheable: bool,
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
/// and gives the same map; it only skips recomputing it. Only stock presets'
/// parameters are cached. (Not in the original.)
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

/// The engine's movement instances, shared by every preset.
pub(super) struct Movements {
    pub list: Vec<Movement>,
}

impl Movements {
    pub fn new() -> Self {
        Self { list: Kind::ENGINE.iter().map(|&k| Movement::new(k)).collect() }
    }

    /// The instance a stock preset's `CurrentShift` names: the first of its class.
    pub fn find(&self, kind: Kind) -> usize {
        self.list.iter().position(|m| m.kind == kind).expect("every class is in the list")
    }

    /// 0x4b8bffcb: a new size, `trans` allocating transition maps. The same size
    /// with a map keeps everything; otherwise the map, transitions and previous
    /// movement are dropped and the map is rebuilt (unless the size is 0).
    pub fn resize(&mut self, i: usize, w: i32, h: i32, trans: bool) {
        let m = &mut self.list[i];
        if m.w == w && m.h == h && !m.map.is_empty() {
            return;
        }
        if !m.map.is_empty() {
            m.map = Vec::new();
            m.free_transitions();
            m.prev = None;
        }
        (m.w, m.h, m.cx, m.cy) = (0, 0, 0, 0);
        if w <= 0 && h <= 0 {
            return;
        }
        let n = (w * h).max(0) as usize;
        m.map = vec![0; n];
        if trans {
            m.step = 0;
            m.trans = vec![vec![0; n]; STEPS as usize];
        } else {
            m.step = STEPS;
        }
        (m.w, m.h, m.cx, m.cy) = (w, h, w >> 1, h >> 1);
        m.params_changed();
    }

    /// 0x4b8bff85.
    pub fn set_prev(&mut self, i: usize, prev: Option<usize>) {
        self.list[i].prev = prev;
    }

    /// 0x4b8bf605: up to three rows of the map, and of the transition maps from the
    /// previous movement's map unless `syncing` (+0x115).
    pub fn build_rows(&mut self, i: usize, rng: &mut MsvcRand, syncing: bool) {
        let m = &self.list[i];
        if m.built || m.map.is_empty() {
            return;
        }
        if let Some(p) = m.prev {
            let pm = &self.list[p];
            if pm.map.is_empty() || pm.w != m.w || pm.h != m.h {
                let m = &mut self.list[i];
                m.prev = None;
                m.free_transitions();
            }
        }
        // The previous movement is never this one (it was current when this one
        // was picked, and the pick skips the current movement).
        let fill = match self.list[i].prev {
            Some(p) if !syncing && p != i && self.list[i].step < STEPS => Some(core::mem::take(&mut self.list[p].map)),
            _ => None,
        };
        let m = &mut self.list[i];
        m.build_rows(rng, fill.as_deref());
        if let (Some(old), Some(p)) = (fill, m.prev) {
            self.list[p].map = old;
        }
    }

    /// 0x4b8bf73e then the copy in 0x4b8c016f: resize to the surface, finish the
    /// map at once if it is not built (dropping any transition), free the previous
    /// movement's map, then pull every pixel of the picture from the scratch
    /// surface through the map, or the transition map of the moment.
    pub fn apply(&mut self, i: usize, e: &mut Engine, rng: &mut MsvcRand, cache: &mut MapCache) {
        if (e.w, e.h) != (self.list[i].w, self.list[i].h) {
            self.resize(i, e.w, e.h, false);
        }
        let m = &mut self.list[i];
        if !m.map.is_empty() && !m.built {
            m.free_transitions();
            m.sync_build(rng, cache);
        }
        if let Some(p) = self.list[i].prev {
            self.resize(p, 0, 0, false);
        }
        let m = &mut self.list[i];
        if m.map.is_empty() {
            return;
        }
        core::mem::swap(&mut e.a, &mut e.b);
        let map = m.get_map(rng);
        for (d, &s) in e.a.iter_mut().zip(map) {
            *d = e.b[s as usize];
        }
    }
}

impl Movement {
    pub fn new(kind: Kind) -> Self {
        // These ctors clear +0x11c; CTileShift's sets its flags to 1.
        let keep_oob =
            !matches!(kind, Kind::Zoom | Kind::RingSpin | Kind::Stretch | Kind::EdgeFalloff | Kind::TrigStretch);
        Self {
            kind,
            params: [0.0; 8],
            flags: if kind == Kind::Tile { 1 } else { 0 },
            w: 0,
            h: 0,
            cx: 0,
            cy: 0,
            map: Vec::new(),
            trans: Vec::new(),
            step: STEPS,
            hold: 15,
            built: false,
            row: 0,
            keep_oob,
            oob: (0, 0),
            prev: None,
            cacheable: false,
            rec: Vec::new(),
        }
    }

    /// A movement of `kind` with `params` at `w`×`h`, for building base maps ahead.
    pub fn sized(kind: Kind, params: [f64; 8], w: i32, h: i32) -> Self {
        let mut m = Self::new(kind);
        m.params = params;
        (m.w, m.h, m.cx, m.cy) = (w, h, w >> 1, h >> 1);
        m
    }

    pub fn key(&self) -> MapKey {
        MapKey { kind: self.kind, params: self.params.map(f64::to_bits), w: self.w, h: self.h }
    }

    pub fn key_for(kind: Kind, params: [f64; 8], w: i32, h: i32) -> MapKey {
        MapKey { kind, params: params.map(f64::to_bits), w, h }
    }

    /// A stock preset's parameters (vtable +4, 0x4b8bf338, then +8).
    pub fn load(&mut self, params: [f64; 8]) {
        self.params = params;
        self.cacheable = true;
        self.params_changed();
    }

    /// Vtable +8 (0x4b8bf7ca), after new parameters: rebuild the map.
    pub fn params_changed(&mut self) {
        self.row = 0;
        self.built = false;
    }

    /// 0x4b8bf474.
    fn free_transitions(&mut self) {
        self.trans = Vec::new();
        self.step = STEPS;
    }

    /// The loop in 0x4b8bf73e, from the cache when the build has not started.
    fn sync_build(&mut self, rng: &mut MsvcRand, cache: &mut MapCache) {
        if self.row == 0 && self.cacheable {
            let key = self.key();
            if let Some(base) = cache.get(&key) {
                for (i, &b) in base.iter().enumerate() {
                    let (x, y) = (i as i32 % self.w, i as i32 / self.w);
                    let (sx, sy) = self.jitter(x, y, b, rng);
                    self.store(x, y, sx, sy, None);
                }
                self.row = self.h;
                self.built = true;
                return;
            }
        }
        let whole = self.row == 0;
        while !self.built {
            self.build_rows(rng, None);
        }
        if whole && self.cacheable {
            cache.insert(self.key(), core::mem::take(&mut self.rec));
        }
        self.rec = Vec::new();
    }

    /// 0x4b8bf605 after its check of the previous movement; `old` is its map when
    /// the transition maps are to be filled.
    fn build_rows(&mut self, rng: &mut MsvcRand, old: Option<&[i32]>) {
        if self.row == 0 {
            self.rec.clear();
        }
        for _ in 0..3 {
            let y = self.row;
            for x in 0..self.w {
                let b = self.base(x, y);
                if self.cacheable {
                    self.rec.push(b);
                }
                let (sx, sy) = self.jitter(x, y, b, rng);
                self.store(x, y, sx, sy, old);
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
    /// With `old`, transition map k (1..=18) gets the source k/19 of the way from
    /// the old map's to the new one.
    fn store(&mut self, x: i32, y: i32, mut sx: i32, mut sy: i32, old: Option<&[i32]>) {
        if sx < 0 || sx >= self.w {
            sx = if self.keep_oob { x } else { self.oob.0 };
        }
        if sy < 0 || sy >= self.h {
            sy = if self.keep_oob { y } else { self.oob.1 };
        }
        let i = (self.w * y + x) as usize;
        self.map[i] = self.w * sy + sx;
        if let Some(old) = old {
            let (o, w) = (old[i] as u32, self.w as u32);
            let (oy, ox) = ((o / w) as i32, (o % w) as i32);
            let (dy, dx) = ((sy - oy) as f64, (sx - ox) as f64);
            for (k, t) in self.trans.iter_mut().enumerate() {
                let f = (k + 1) as f64 * 0.05263157894736842;
                t[i] = ftol(f * dx) + (ftol(f * dy) + oy) * self.w + ox;
            }
        }
    }

    /// 0x4b8bf4b3: the map to use this frame. During a transition each step lasts
    /// `rand() % 15 + 1` frames (the first what was left of the last transition).
    fn get_map(&mut self, rng: &mut MsvcRand) -> &[i32] {
        if self.step < STEPS {
            let hold = self.hold;
            self.hold -= 1;
            if hold < 1 {
                self.step += 1;
                self.hold = rng.rand() % 15 + 1;
            }
            if self.step < STEPS {
                return &self.trans[self.step as usize];
            }
            self.free_transitions();
        }
        &self.map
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

    /// Half the diagonal (CZoomShift, CTrigShift: never 0).
    fn half_diagonal(&self, nonzero: bool) -> f64 {
        let d = ((self.w * self.w + self.h * self.h) as f64).sqrt() * 0.5;
        if nonzero && d == 0.0 { TINY } else { d }
    }

    /// CTrigShift's pull, also the first part of CTrigStretchShift: rotate by dbl1
    /// and pull in by `(r / d) · w · dbl2 · g`, g a cosine or sine of θ by dbl3.
    fn trig(&self, x: i32, y: i32, d: f64) -> (f64, f64) {
        let p = &self.params;
        let (theta, r) = self.polar(x, y);
        let g = match ftol(p[2]) {
            0 => fcos(theta).fmul(TWO_OVER_PI),
            1 => fsin(theta).fmul(TWO_OVER_PI),
            2 if x % 2 == 0 => fcos(theta).fmul(TWO_OVER_PI),
            2 => fsin(theta).fmul(TWO_OVER_PI),
            _ => 0.0,
        };
        (theta + p[0], r - r / d * (self.w as f64 * p[1]) * g)
    }

    /// Vtable +0xc: new random parameters (Randomization).
    pub fn randomize(&mut self, rng: &mut MsvcRand) {
        let rk = |rng: &mut MsvcRand| rng.rand() as f64 * RK;
        let f = |v: f32| v as f64;
        let p = &mut self.params;
        match self.kind {
            // 0x4b8c5a2d.
            Kind::Linear => {
                p[0] = (rng.rand() % 6 - 3) as f64;
                p[1] = (rng.rand() % 6 - 3) as f64;
            }
            // 0x4b8c5b09.
            Kind::Thingus => {
                p[0] = rk(rng) * f(0.8) - f(0.4);
                p[1] = rk(rng) * f(0.2);
            }
            // 0x4b8c5c49.
            Kind::Zoom => {
                p[0] = rk(rng) * f(0.1) - f(0.05);
                p[1] = rk(rng) * 0.2 - f(0.1);
            }
            // 0x4b8c5dc1.
            Kind::RingSpin => {
                p[0] = rk(rng) * f(0.1) - f(0.05);
                p[1] = rk(rng) * 0.8;
            }
            // 0x4b8c5f39.
            Kind::Stretch => {
                p[0] = rk(rng) * f(0.1) - f(0.05);
                p[1] = rk(rng) * 0.3;
            }
            // 0x4b8c6085.
            Kind::Tile => p[0] = rk(rng) * 0.2,
            // 0x4b8c61cd.
            Kind::Trig => {
                p[0] = rk(rng) * f(0.1) - f(0.05);
                p[1] = rk(rng) * 0.1 - f(0.05);
                p[2] = (rng.rand() % 3) as f64;
            }
            // 0x4b8c6399.
            Kind::SinShimmer => {
                p[0] = rk(rng) * 10.0 - 5.0;
                let v = rk(rng);
                p[1] = v + v;
                p[2] = (rng.rand() % 2) as f64;
            }
            // 0x4b8c64c1.
            Kind::EdgeFalloff => {
                p[0] = rk(rng) * f(0.1);
                p[1] = (rng.rand() % 4) as f64;
            }
            // 0x4b8c6601.
            Kind::Starburst => {
                p[0] = rk(rng) * f(0.1) - f(0.05);
                p[1] = rk(rng) * 0.3;
                let m = rng.rand() % 40;
                p[2] = (m % 2 + m) as f64;
                p[3] = (rng.rand() % 2) as f64;
            }
            // 0x4b8c67d1.
            Kind::Swirl => {
                p[0] = rk(rng) * f(0.1) - f(0.05);
                p[1] = (rng.rand() % 20) as f64 - 10.0;
                p[2] = (rng.rand() % 24) as f64 - 12.0;
            }
            // 0x4b8c6cf9.
            Kind::TrigStretch => {
                p[0] = rk(rng) * f(0.1) - f(0.05);
                p[1] = rk(rng) * 0.1 - f(0.05);
                p[2] = (rng.rand() % 3) as f64;
                p[3] = rk(rng) * 0.3;
            }
            // 0x4b8c699d.
            Kind::Twirlocity => {
                p[0] = (rng.rand() % 50 + 1) as f64;
                p[1] = rk(rng) * f(0.6);
                p[2] = (rng.rand() % 10) as f64;
            }
            // 0x4b8c6afd.
            Kind::Shiitake => {
                p[0] = rk(rng) * 11.0 - 1.0;
                p[1] = if rng.rand() % 100 == 0 { rk(rng) * f(50.265484) } else { rk(rng) * f(0.15707964) };
                p[2] = if rng.rand() % 100 == 0 { rk(rng) * 8.0 } else { rk(rng) * f(0.05) };
                p[3] = match rng.rand() % 10 {
                    0 => rng.rand() % 100 + 1,
                    t if t < 4 => rng.rand() % 5 + 1,
                    _ => rng.rand() % 2 + 1,
                } as f64;
            }
        }
        self.cacheable = false;
    }

    /// Vtable +0x20: where pixel (x, y) takes its colour from, before
    /// [`Movement::jitter`].
    fn base(&self, x: i32, y: i32) -> (i32, i32) {
        let p = &self.params;
        match self.kind {
            // 0x4b8c5a6e: a constant offset.
            Kind::Linear => (x + ftol(p[0]), y + ftol(p[1])),
            // 0x4b8c5b56: d = (w/4 - r) / (3w/4); push out by w·dbl2·d, rotate by d·dbl1.
            Kind::Thingus => {
                let (theta, r) = self.polar(x, y);
                let w = self.w;
                let d = ((w >> 2) as f64 - r) / ((w >> 1) + (w >> 2)) as f64;
                let r = w as f64 * p[1] * d + r;
                self.cartesian(d * p[0] + theta, r)
            }
            // 0x4b8c5c9c: rotate by dbl1, pull in by (r / half diagonal) · w · dbl2.
            Kind::Zoom => {
                let d = self.half_diagonal(true);
                let (theta, r) = self.polar(x, y);
                let r = r - r / d * (self.w as f64 * p[1]);
                self.cartesian(theta + p[0], r)
            }
            // 0x4b8c6231.
            Kind::Trig => {
                let (theta, r) = self.trig(x, y, self.half_diagonal(true));
                self.cartesian(theta, r)
            }
            // 0x4b8c63f3: one axis (dbl3: 0 y, 1 x, else none) moves by
            // dbl1 · (sin(x·dbl2) + sin(y·dbl2)).
            Kind::SinShimmer => {
                let s = |c: i32| fsin(c as f64 * p[1]);
                let wave = |a: i32, b: i32| ftol(a as f64 - s(b).fadd_ext(s(a)) * p[0]);
                match ftol(p[2]) {
                    0 => (x, wave(y, x)),
                    1 => (wave(x, y), y),
                    _ => (x, y),
                }
            }
            // 0x4b8c6502: dbl2 picks an edge (0 left, 1 top, 2 right, 3 bottom) that
            // the picture streams away from, scaled by dbl1 + 1.
            Kind::EdgeFalloff => {
                let k = p[0] + 1.0;
                let from_end = |c: i32, n: i32| {
                    let t = (n - c - 1) as f64;
                    c - ftol(k * t - t)
                };
                match ftol(p[1]) {
                    0 => (ftol(k * x as f64), y),
                    1 => (x, ftol(k * y as f64)),
                    2 => (from_end(x, self.w), y),
                    3 => (x, from_end(y, self.h)),
                    _ => (x, y),
                }
            }
            // 0x4b8c6d74: two parts CTrigShift (without the zero guard) to one part
            // CStretchShift with n = h · dbl4, in θ and r.
            Kind::TrigStretch => {
                let (t1, r1) = self.trig(x, y, self.half_diagonal(false));
                let (t2, r2) = self.polar(x, y);
                let q = r2 / (self.w >> 1) as f64;
                let n = ftol(self.h as f64 * p[3]) as f64;
                let r3 = r2 - n * q * q * q;
                let r = (r1 + r1 + r3) * 0.3333333333333333;
                let theta = (t1 + t1 + (q * p[0] + t2)) * 0.3333333333333333;
                self.cartesian(theta, r)
            }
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
