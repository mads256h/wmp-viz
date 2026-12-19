//! The shift functions behind the Shift effect (`CToleranceShiftEffect` subclasses).
//! Each maps a destination pixel `(x, y)` to the source pixel it is copied from.
//! See `docs/re/alchemy-shift.md`.

use super::effect::EffectBase;
use super::random::{rand_double, safe_mod};
use crate::Rand;
use crate::x87::{fcos, fcos_ext, fpatan, fsin, fsin_ext, ftol, round_float};

/// `float` pi as used by the originals (`3.1415927f`).
const PI_F32: f64 = 3.1415927410125732;

/// A `CToleranceShiftEffect`: base fields plus one of the shift functions.
pub struct ShiftChild {
    pub base: EffectBase,
    /// `+0x48`: may be combined with a second shift (averaged).
    pub combinable: bool,
    /// `+0x49`: transitions into or out of it are immediate.
    pub instant: bool,
    /// `+0x4a`: out-of-range results keep the original coordinate; otherwise
    /// they use `fallback`.
    pub out_of_range_identity: bool,
    /// `+0x4c`, `+0x50`. Always 0 in the shipped code.
    pub fallback: (i32, i32),
    pub kind: ShiftKind,
}

pub enum ShiftKind {
    Linear(Linear),
    Stretch(Stretch),
    Snafu(Snafu),
    OScope(Box<OScope>),
}

impl ShiftChild {
    fn new(class_name: &'static str, name_id: u32, kind: ShiftKind) -> Self {
        let mut base = EffectBase::new(class_name);
        base.name_id = name_id;
        Self { base, combinable: true, instant: false, out_of_range_identity: true, fallback: (0, 0), kind }
    }

    /// `CTShiftLinear::CTShiftLinear` (0x4b0df43c).
    pub fn linear() -> Self {
        let mut c = Self::new("CTShiftLinear", 0x69, ShiftKind::Linear(Linear::default()));
        c.out_of_range_identity = false;
        c
    }

    /// `CTShiftStretch::CTShiftStretch` (0x4b0ded50).
    pub fn stretch() -> Self {
        Self::new("CTShiftStretch", 0x6a, ShiftKind::Stretch(Stretch::default()))
    }

    /// `CTShiftSnafu::CTShiftSnafu` (0x4b0df2c7).
    pub fn snafu() -> Self {
        Self::new("CTShiftSnafu", 0x72, ShiftKind::Snafu(Snafu { step: 1, size: 1, vertical: false }))
    }

    /// `CToleranceShiftOScope::CToleranceShiftOScope` (0x4b0df9cd). Randomizes
    /// itself, consuming `rand()`.
    pub fn oscope(rng: &mut dyn Rand) -> Self {
        let o = OScope {
            spin: 0.0,
            radius: 50,
            tiles: 10,
            fold: 0,
            inner: 0,
            checker: 1,
            stretch: Self::stretch(),
            linear: Self::linear(),
            snafu: Self::snafu(),
            center_x: 0,
            center_y: 0,
            circle_left: 0,
            circle_top: 0,
        };
        let mut c = Self::new("CToleranceShiftOScope", 0x6d, ShiftKind::OScope(Box::new(o)));
        c.out_of_range_identity = false;
        c.instant = true;
        c.combinable = false;
        c.randomize(rng);
        c
    }

    /// `CToleranceRenderEffect::SetSize` followed by the class's `SizeChange`.
    pub fn set_size(&mut self, width: i32, height: i32) {
        let b = &mut self.base;
        b.width = width;
        b.height = height;
        b.half_width = width >> 1;
        b.half_height = height >> 1;
        b.half_diagonal = ((width * width + height * height) as f64).sqrt() * 0.5;
        match &mut self.kind {
            ShiftKind::Stretch(s) => s.on_set_params(&self.base),
            ShiftKind::OScope(o) => o.size_change(&self.base),
            ShiftKind::Linear(_) | ShiftKind::Snafu(_) => {}
        }
    }

    pub fn randomize(&mut self, rng: &mut dyn Rand) {
        match &mut self.kind {
            ShiftKind::Linear(l) => l.randomize(rng),
            ShiftKind::Stretch(s) => {
                s.randomize(rng);
                s.on_set_params(&self.base);
            }
            ShiftKind::Snafu(s) => s.randomize(rng),
            ShiftKind::OScope(o) => o.randomize(rng),
        }
    }

    /// `FormShift` (vtable +0x30).
    #[inline]
    pub fn form_shift(&self, x: &mut i32, y: &mut i32) {
        match &self.kind {
            ShiftKind::Linear(l) => l.form_shift(&self.base, x, y),
            ShiftKind::Stretch(s) => s.form_shift(&self.base, x, y),
            ShiftKind::Snafu(s) => s.form_shift(&self.base, x, y),
            ShiftKind::OScope(o) => o.form_shift(&self.base, x, y),
        }
    }
}

/// `CTShiftLinear`: scroll, scale and/or ripple.
#[derive(Clone, Debug)]
pub struct Linear {
    pub dx: i32,
    pub dy: i32,
    /// `+0x60`: scale (modes below) instead of scrolling by `(dx, dy)`.
    pub scaled: bool,
    pub scale_x: f64,
    pub scale_y: f64,
    /// `+0x78`, 0..8: which axes scale and towards which edge.
    pub mode: i32,
    /// `+0x7c`: 0 none, 1 horizontal ripple, 2 vertical ripple.
    pub wave: i32,
    pub frequency: i32,
}

impl Default for Linear {
    fn default() -> Self {
        Self { dx: 1, dy: 1, scaled: false, scale_x: 0.5, scale_y: 0.5, mode: 0, wave: 0, frequency: 4 }
    }
}

impl Linear {
    /// `CTShiftLinear::Randomize` (0x4b0deaaa).
    fn randomize(&mut self, rng: &mut dyn Rand) {
        loop {
            self.dx = rng.rand() % 7 - 3;
            self.dy = rng.rand() % 7 - 3;
            if self.dx != 0 || self.dy != 0 {
                break;
            }
        }
        self.scaled = rng.rand() % 3 != 0;
        self.scale_x = rand_double(rng, 0.0, 0.1);
        self.scale_y = rand_double(rng, 0.0, 0.1);
        self.mode = rng.rand() % 8;
        self.wave = rng.rand() % 3;
        self.frequency = rng.rand() % 15 + 1;
    }

    /// `CTShiftLinear::FormShift` (0x4b0deb4d).
    fn form_shift(&self, b: &EffectBase, x: &mut i32, y: &mut i32) {
        if !self.scaled {
            *x += self.dx;
            *y += self.dy;
        } else {
            let fx = self.scale_x + 1.0;
            let fy = self.scale_y + 1.0;
            // Scale towards the left/top edge, or (the "far" variants) towards the right/bottom.
            let near_x = |x: &mut i32| *x = ftol(fx * *x as f64);
            let far_x = |x: &mut i32| {
                let t = (b.width - *x - 1) as f64;
                *x -= ftol(fx * t - t);
            };
            let near_y = |y: &mut i32| *y = ftol(fy * *y as f64);
            let far_y = |y: &mut i32| {
                let t = (b.height - *y - 1) as f64;
                *y -= ftol(fy * t - t);
            };
            match self.mode {
                0 => near_x(x),
                1 => near_y(y),
                2 => far_x(x),
                3 => far_y(y),
                4 => {
                    near_x(x);
                    near_y(y);
                }
                5 => {
                    far_x(x);
                    far_y(y);
                }
                6 => {
                    near_x(x);
                    far_y(y);
                }
                7 => {
                    far_x(x);
                    near_y(y);
                }
                _ => {}
            }
        }
        match self.wave {
            1 => {
                let a = *y as f64 / b.height as f64 * self.frequency as f64 * PI_F32;
                let v = fsin(a).fmul((self.dy * 3) as f64) as f32;
                *x += round_float(v);
            }
            2 => {
                let a = *x as f64 / b.width as f64 * self.frequency as f64 * PI_F32;
                let v = fsin(a).fmul((self.dx * 3) as f64) as f32;
                *y += round_float(v);
            }
            _ => {}
        }
    }
}

/// `CTShiftStretch`: radial zoom with a cubic falloff, plus a (rippling) twist.
#[derive(Clone, Debug)]
pub struct Stretch {
    /// `+0x58`: twist per unit of normalized radius.
    pub twist: f64,
    /// `+0x60`: cubic falloff strength, as a fraction of the height.
    pub falloff: f64,
    /// `+0x68`: use `(center_fx, center_fy)` instead of the image centre.
    pub custom_center: bool,
    pub center_fx: f64,
    pub center_fy: f64,
    /// `+0x80`: twist follows `sin(ripples * pi * r)`.
    pub ripple: bool,
    pub ripples: i32,
    pub center_x: i32,
    pub center_y: i32,
    pub falloff_px: i32,
    /// `+0x98`: distance from the centre to the farthest corner.
    pub max_radius: f64,
}

impl Default for Stretch {
    fn default() -> Self {
        Self {
            twist: 0.01,
            falloff: 0.1,
            custom_center: false,
            center_fx: 0.5,
            center_fy: 0.5,
            ripple: false,
            ripples: 5,
            center_x: 0,
            center_y: 0,
            falloff_px: 0,
            max_radius: 100.0,
        }
    }
}

fn line_distance(x1: i32, y1: i32, x2: i32, y2: i32) -> f64 {
    let dx = (x2 - x1).abs();
    let dy = (y2 - y1).abs();
    ((dy * dy + dx * dx) as f64).sqrt()
}

fn double_ensure_range(v: &mut f64, lo: f64, hi: f64) {
    if lo <= *v {
        if *v <= hi {
            return;
        }
        *v = hi;
    } else {
        *v = lo;
    }
}

impl Stretch {
    /// `CTShiftStretch::Randomize` (0x4b0deedf), without the trailing `OnSetParams`.
    fn randomize(&mut self, rng: &mut dyn Rand) {
        self.ripple = rng.rand() % 2 == 0;
        self.ripples = rng.rand() % 15 + 1;
        let t = if self.ripple { 0.22 } else { 0.1 };
        self.twist = rand_double(rng, -t, t);
        self.falloff = rand_double(rng, 0.05, 0.3);
        self.custom_center = rng.rand() % 2 == 0;
        self.center_fx = rand_double(rng, 0.05, 0.95);
        self.center_fy = rand_double(rng, 0.05, 0.95);
    }

    /// `CTShiftStretch::OnSetParams` (0x4b0df091).
    fn on_set_params(&mut self, b: &EffectBase) {
        double_ensure_range(&mut self.center_fx, 0.01, 0.99);
        double_ensure_range(&mut self.center_fy, 0.01, 0.99);
        let (w, h) = (b.width, b.height);
        self.center_x = ftol(w as f64 * self.center_fx);
        self.center_y = ftol(h as f64 * self.center_fy);
        self.falloff_px = ftol(h as f64 * self.falloff);
        let (cx, cy) = (self.center_x, self.center_y);
        let d = [
            line_distance(cx, cy, 0, 0),
            line_distance(cx, cy, w, 0),
            line_distance(cx, cy, w, h),
            line_distance(cx, cy, 0, h),
        ];
        let mut m = 0.0;
        for v in d {
            if m < v {
                m = v;
            }
        }
        self.max_radius = m;
    }

    /// `CTShiftStretch::FormShift` (0x4b0defc0).
    fn form_shift(&self, b: &EffectBase, x: &mut i32, y: &mut i32) {
        let (cx, cy) = if self.custom_center { (self.center_x, self.center_y) } else { (b.half_width, b.half_height) };
        let dx = *x - cx;
        let dy = *y - cy;
        let angle = fpatan(dy as f64, dx as f64);
        let r = ((dy * dy + dx * dx) as f64).sqrt();
        let q = r / self.max_radius;
        let r2 = r - self.falloff_px as f64 * q * q * q;
        let twist = if self.ripple { fsin(self.ripples as f64 * q * PI_F32).fmul(self.twist) } else { q * self.twist };
        let a = angle.fadd(twist);
        *x = ftol(fcos(a).fmul(r2)) + cx;
        *y = ftol(fsin(a).fmul(r2)) + cy;
    }
}

/// `CTShiftSnafu`: blocky displacement in a checkerboard of `size`-pixel cells.
#[derive(Clone, Debug)]
pub struct Snafu {
    pub step: i32,
    pub size: i32,
    pub vertical: bool,
}

impl Snafu {
    /// `CTShiftSnafu::Randomize` (0x4b0df376).
    fn randomize(&mut self, rng: &mut dyn Rand) {
        self.size = rng.rand() % 40 + 1;
        self.step = rng.rand() % 4 + 1;
        self.vertical = rng.rand() % 4 == 0;
    }

    /// `CTShiftSnafu::FormShift` (0x4b0df3b3).
    fn form_shift(&self, b: &EffectBase, x: &mut i32, y: &mut i32) {
        let my = safe_mod(*y, self.size << 1);
        let mx = safe_mod(*x, self.size << 1);
        let s = self.size;
        if self.vertical {
            if mx > s {
                *y += self.step;
            } else {
                *y -= self.step;
            }
        } else if my > s {
            if b.width - *x < s && mx > my - s {
                *y += self.step;
            } else {
                *x += self.step;
            }
        } else if *x < s && mx > my {
            *y += self.step;
        } else {
            *x -= self.step;
        }
    }
}

/// `CToleranceShiftOScope`: folds/mirrors the image, then applies an inner
/// shift (one of its own Stretch/Linear/Snafu, or a spin) to part of it.
pub struct OScope {
    /// `+0x68`: rotation of the spin inner mode.
    pub spin: f64,
    /// `+0x80`: radius of the tiled circle (fold 3).
    pub radius: i32,
    /// `+0x84`: tile size of fold 3.
    pub tiles: i32,
    /// `+0x88`, 0..5: 0 mirror, 1 diagonal fold, 2 radial fold, 3 tiled circle, 4 checker.
    pub fold: i32,
    /// `+0x8c`, 0..4: inner shift: 0 stretch, 1 linear, 2 snafu, 3 spin.
    pub inner: i32,
    /// `+0x90`: checker cell size (fold 4).
    pub checker: i32,
    pub stretch: ShiftChild,
    pub linear: ShiftChild,
    pub snafu: ShiftChild,
    /// `+0x228`, `+0x22c`: width/2, height/2.
    pub center_x: i32,
    pub center_y: i32,
    /// `+0x230`, `+0x234`: top-left of the fold-3 circle.
    pub circle_left: i32,
    pub circle_top: i32,
}

impl OScope {
    fn update_circle(&mut self) {
        self.circle_left = self.center_x - self.radius;
        self.circle_top = self.center_y - self.radius;
    }

    /// `CToleranceShiftOScope::SizeChange` (0x4b0df5bc).
    fn size_change(&mut self, b: &EffectBase) {
        self.center_x = b.width >> 1;
        self.center_y = b.height >> 1;
        self.linear.set_size(b.width, b.height);
        self.stretch.set_size(b.width, b.height);
        self.snafu.set_size(b.width, b.height);
        self.update_circle();
    }

    /// `CToleranceShiftOScope::Randomize` (0x4b0df619).
    fn randomize(&mut self, rng: &mut dyn Rand) {
        self.fold = rng.rand() % 5;
        self.inner = rng.rand() % 4;
        match self.inner {
            0 => self.stretch.randomize(rng),
            1 => self.linear.randomize(rng),
            2 => self.snafu.randomize(rng),
            3 => self.spin = rand_double(rng, -0.2, 0.2),
            _ => {}
        }
        if self.fold == 3 {
            self.radius = rng.rand() % 250 + 5;
            self.tiles = rng.rand() % 50 + 3;
            self.update_circle();
        } else if self.fold == 4 {
            self.checker = if rng.rand() % 10 == 0 { rng.rand() % 300 + 1 } else { 1 };
        }
    }

    /// `CToleranceShiftOScope::DoInPlacePixel` (0x4b0df1cb).
    fn in_place(&self, b: &EffectBase, x: &mut i32, y: &mut i32) {
        match self.inner {
            0 => self.stretch.form_shift(x, y),
            1 => self.linear.form_shift(x, y),
            2 => self.snafu.form_shift(x, y),
            3 => {
                let dx = b.half_width - *x;
                let dy = b.half_height - *y;
                let r = ((dy * dy + dx * dx) as f64).sqrt();
                let a = fpatan(dy as f64, dx as f64).fadd(self.spin);
                *y = ftol(fsin(a).fmul(r));
                *x = ftol(fcos(a).fmul(r));
                *y = b.height - b.half_height - *y;
                *x = b.width - b.half_width - *x;
            }
            _ => {}
        }
    }

    /// Mirrors the right/bottom halves; returns whether anything was mirrored.
    fn mirror(&self, b: &EffectBase, x: &mut i32, y: &mut i32) -> bool {
        let mut changed = false;
        if *x > self.center_x {
            *x = b.width - *x;
            changed = true;
        }
        if *y > self.center_y {
            *y = b.height - *y;
            changed = true;
        }
        changed
    }

    /// `CToleranceShiftOScope::FormShift` (0x4b0df6ef).
    fn form_shift(&self, b: &EffectBase, x: &mut i32, y: &mut i32) {
        let (w, h) = (b.width, b.height);
        match self.fold {
            0 => {
                if !self.mirror(b, x, y) {
                    self.in_place(b, x, y);
                }
            }
            1 => {
                let fold_y = |y: &mut i32| {
                    if *y < self.center_y {
                        *y = self.center_y - *y;
                    } else {
                        *y -= self.center_y;
                    }
                };
                if w * *y < h * *x {
                    if w * *y < (w - *x) * h {
                        if *x < self.center_x {
                            self.in_place(b, x, y);
                        } else {
                            *x = self.center_x * 2 - *x;
                        }
                    } else {
                        *x = self.center_x - *x + w;
                        fold_y(y);
                    }
                } else if w * *y < (w - *x) * h {
                    *x = self.center_x - *x;
                    fold_y(y);
                } else {
                    *y = h - *y;
                    if *x > self.center_x {
                        *x = self.center_x * 2 - *x;
                    }
                }
            }
            2 => {
                let (cx, cy) = (b.half_width, b.half_height);
                let dx = *x - cx;
                let dy = *y - cy;
                let a = fpatan(dy as f64, dx as f64);
                let r = ((dy * dy + dx * dx) as f64).sqrt();
                let seg = b.half_diagonal * 0.5;
                if ftol(r) / ftol(seg) == 0 {
                    if !self.mirror(b, x, y) {
                        self.in_place(b, x, y);
                    }
                } else {
                    let r2 = r - (r - seg) * 2.0;
                    *x = ftol(fcos_ext(a).fmul(r2)) + cx;
                    *y = ftol(fsin_ext(a).fmul(r2)) + cy;
                }
            }
            3 => {
                let dx = b.half_width - *x;
                let dy = b.half_height - *y;
                let d = ((dy * dy + dx * dx) as f64).sqrt();
                if (self.radius as f64) < d {
                    let mx = safe_mod(*x, self.tiles + 2);
                    let my = safe_mod(*y, self.tiles + 2);
                    let f = (self.radius as f64 + self.radius as f64) / self.tiles as f64;
                    *x = round_float((mx as f64 * f) as f32) + self.circle_left;
                    *y = round_float((my as f64 * f) as f32) + self.circle_top;
                } else {
                    self.in_place(b, x, y);
                }
            }
            4 => {
                let k = self.checker;
                if k != 0 && ((*x / k) % 2 != 0 || (*y / k) % 2 != 0) {
                    return;
                }
                self.in_place(b, x, y);
            }
            _ => {}
        }
    }
}
