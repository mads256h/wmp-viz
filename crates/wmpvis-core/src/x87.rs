//! Emulation of the x87 operations the originals use, as they behave with the
//! Windows default control word `0x027F` (53-bit precision, round to nearest).
//!
//! With that precision control, `fadd`/`fsub`/`fmul`/`fdiv`/`fsqrt` round to a
//! 53-bit mantissa, so they are plain `f64` operations. The transcendental
//! instructions (`fsin`, `fcos`, `fpatan`) ignore precision control and leave a
//! 64-bit-mantissa result on the stack; it is only rounded to 53 bits by the next
//! arithmetic instruction that consumes it. [`Ext`] models such a stack value as a
//! double-double: the functions compute to ~106 bits, then round to the
//! register's 64-bit mantissa ([`Ext::round64`]). (The hardware's own results can
//! be off by an ulp of that mantissa; the originals' arguments have not hit that.)
//!
//! Everything here is implemented without the platform's libm so that native and
//! WebAssembly builds produce identical results.

/// An x87 register value that hasn't been rounded to `f64` yet: `hi + lo`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ext {
    pub hi: f64,
    pub lo: f64,
}

#[inline]
fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let bb = s - a;
    (s, (a - (s - bb)) + (b - bb))
}

#[inline]
fn quick_two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    (s, b - (s - a))
}

#[inline]
fn two_prod(a: f64, b: f64) -> (f64, f64) {
    let p = a * b;
    (p, a.mul_add(b, -p))
}

impl Ext {
    pub const fn from_f64(v: f64) -> Self {
        Self { hi: v, lo: 0.0 }
    }

    #[inline]
    fn add(self, o: Ext) -> Ext {
        let (s1, s2) = two_sum(self.hi, o.hi);
        let (t1, t2) = two_sum(self.lo, o.lo);
        let (s1, s2) = quick_two_sum(s1, s2 + t1);
        let (hi, lo) = quick_two_sum(s1, s2 + t2);
        Ext { hi, lo }
    }

    #[inline]
    fn neg(self) -> Ext {
        Ext { hi: -self.hi, lo: -self.lo }
    }

    #[inline]
    fn mul(self, o: Ext) -> Ext {
        let (p1, p2) = two_prod(self.hi, o.hi);
        let p2 = p2 + (self.hi * o.lo + self.lo * o.hi);
        let (hi, lo) = quick_two_sum(p1, p2);
        Ext { hi, lo }
    }

    #[inline]
    fn mul_f(self, b: f64) -> Ext {
        let (p1, p2) = two_prod(self.hi, b);
        let (hi, lo) = quick_two_sum(p1, p2 + self.lo * b);
        Ext { hi, lo }
    }

    #[inline]
    fn div_f(self, b: f64) -> Ext {
        let q1 = self.hi / b;
        let (p1, p2) = two_prod(q1, b);
        let (s, e) = two_sum(self.hi, -p1);
        let q2 = (s + (e - p2 + self.lo)) / b;
        let (hi, lo) = quick_two_sum(q1, q2);
        Ext { hi, lo }
    }

    #[inline]
    fn div(self, o: Ext) -> Ext {
        let q1 = self.hi / o.hi;
        let r = self.add(o.mul_f(q1).neg());
        let q2 = r.hi / o.hi;
        let r = r.add(o.mul_f(q2).neg());
        let q3 = r.hi / o.hi;
        let (hi, lo) = quick_two_sum(q1, q2);
        Ext { hi, lo }.add(Ext::from_f64(q3))
    }

    /// Rounded to a 64-bit mantissa (to nearest, ties to even), as an x87 register
    /// holds a transcendental's result.
    pub fn round64(self) -> Ext {
        if self.lo == 0.0 || !self.hi.is_finite() {
            return self;
        }
        // The spacing of 64-bit mantissas in hi's binade, halved below a power of
        // two when lo takes the value under it.
        let bits = self.hi.abs().to_bits();
        let e = ((bits >> 52) & 0x7ff) as i32 - 1023;
        let mut q = 2f64.powi(e - 63);
        if bits & ((1 << 52) - 1) == 0 && (self.lo < 0.0) == (self.hi > 0.0) {
            q *= 0.5;
        }
        let lo = (self.lo / q).round_ties_even() * q;
        let (hi, lo) = quick_two_sum(self.hi, lo);
        Ext { hi, lo }
    }

    /// The value rounded to `f64`, as `fst qword` would store it.
    #[inline]
    pub fn to_f64(self) -> f64 {
        self.hi + self.lo
    }

    /// The value rounded once to `f32`, as `fstp dword` stores a register.
    /// (`to_f64() as f32` would round twice.)
    pub fn to_f32(self) -> f32 {
        let f = self.hi as f32;
        let back = f as f64;
        if back == self.hi || self.lo == 0.0 {
            return f;
        }
        // `hi` lies between two floats. It rounded to the nearer one, which is right
        // unless `hi` is exactly halfway; then `lo` decides.
        let other = if self.hi > back { f.next_up() } else { f.next_down() };
        if (back + other as f64) * 0.5 != self.hi {
            return f;
        }
        let (lower, upper) = if other > f { (f, other) } else { (other, f) };
        if self.lo > 0.0 { upper } else { lower }
    }

    /// `fmul` by a 53-bit operand: the exact product rounded to `f64`.
    #[inline]
    pub fn fmul(self, b: f64) -> f64 {
        let (p, e) = two_prod(self.hi, b);
        p + (e + self.lo * b)
    }

    /// `fadd` of a 53-bit operand: the exact sum rounded to `f64`.
    #[inline]
    pub fn fadd(self, b: f64) -> f64 {
        let (s, e) = two_sum(self.hi, b);
        s + (e + self.lo)
    }

    /// `fsub` of two register values, rounded to `f64`: `self - o`.
    #[inline]
    pub fn fsub(self, o: Ext) -> f64 {
        self.add(o.neg()).to_f64()
    }
}

// pi/2 split into three doubles (~160 bits).
const PIO2_1: f64 = core::f64::consts::FRAC_PI_2;
const PIO2_2: f64 = 6.123233995736766e-17;
const PIO2_3: f64 = -1.4973849048591698e-33;

/// Reduces `x` to `r` in [-pi/4, pi/4] with `x = r + k*pi/2`; returns `(r, k mod 4)`.
fn reduce(x: Ext) -> (Ext, i32) {
    let k = (x.hi * core::f64::consts::FRAC_2_PI).round();
    let mut r = x;
    for p in [PIO2_1, PIO2_2, PIO2_3] {
        let (m, e) = two_prod(k, p);
        r = r.add(Ext { hi: -m, lo: -e });
    }
    (r, (k as i64).rem_euclid(4) as i32)
}

/// Taylor series of sin and cos for |r| <= pi/4, in double-double.
fn sin_cos_reduced(r: Ext) -> (Ext, Ext) {
    let r2 = r.mul(r);
    // sin
    let mut term = r;
    let mut s = r;
    let mut n = 1.0;
    for _ in 0..14 {
        term = term.mul(r2).neg().div_f((n + 1.0) * (n + 2.0));
        n += 2.0;
        s = s.add(term);
    }
    // cos
    let mut term = Ext::from_f64(1.0);
    let mut c = term;
    let mut n = 0.0;
    for _ in 0..14 {
        term = term.mul(r2).neg().div_f((n + 1.0) * (n + 2.0));
        n += 2.0;
        c = c.add(term);
    }
    (s, c)
}

fn sin_cos(x: Ext) -> (Ext, Ext) {
    let (r, q) = reduce(x);
    let (s, c) = sin_cos_reduced(r);
    match q {
        0 => (s, c),
        1 => (c, s.neg()),
        2 => (s.neg(), c.neg()),
        _ => (c.neg(), s),
    }
}

/// `fsin` of a register value.
pub fn fsin_ext(x: Ext) -> Ext {
    sin_cos(x).0.round64()
}

/// `fcos` of a register value.
pub fn fcos_ext(x: Ext) -> Ext {
    sin_cos(x).1.round64()
}

/// `fsin` of a 53-bit value.
pub fn fsin(x: f64) -> Ext {
    fsin_ext(Ext::from_f64(x))
}

/// `fcos` of a 53-bit value.
pub fn fcos(x: f64) -> Ext {
    fcos_ext(Ext::from_f64(x))
}

/// `fptan` of a 53-bit value: the tangent (the 1.0 it also pushes is left out).
pub fn fptan(x: f64) -> Ext {
    let (s, c) = sin_cos(Ext::from_f64(x));
    s.div(c).round64()
}

/// `fpatan` with `ST1 = y`, `ST0 = x`: `atan2(y, x)` in (-pi, pi].
pub fn fpatan(y: f64, x: f64) -> Ext {
    if y == 0.0 && x == 0.0 {
        return Ext::from_f64(if x.is_sign_negative() { core::f64::consts::PI.copysign(y) } else { y });
    }
    // Newton refinement of a double-precision estimate: theta += (y cos - x sin) / (x cos + y sin).
    let mut t = Ext::from_f64(y.atan2(x));
    for _ in 0..2 {
        let (s, c) = sin_cos(t);
        let num = c.mul_f(y).add(s.mul_f(x).neg());
        let den = c.mul_f(x).add(s.mul_f(y));
        t = t.add(num.div(den));
    }
    t.round64()
}

/// msvcrt `_ftol`: truncates toward zero via a 64-bit `fistp` and returns the low
/// 32 bits. Out-of-range values and NaN give the integer indefinite (0x8000…0),
/// whose low half is 0.
#[inline]
pub fn ftol(x: f64) -> i32 {
    if x.abs() < 9.223372036854775e18 { x.trunc() as i64 as i32 } else { 0 }
}

/// mpvis.dll `RoundFloat(float)`: rounds half away from zero (`v <= 0` subtracts).
#[inline]
pub fn round_float(v: f32) -> i32 {
    let d = v as f64;
    if d > 0.0 { ftol(d + 0.5) } else { ftol(d - 0.5) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sin_cos_match_f64_closely() {
        for i in -400..400 {
            let x = i as f64 * 0.0371;
            let s = fsin(x).to_f64();
            let c = fcos(x).to_f64();
            assert!((s - x.sin()).abs() <= 2e-16, "sin {x}: {s} vs {}", x.sin());
            assert!((c - x.cos()).abs() <= 2e-16, "cos {x}: {c} vs {}", x.cos());
        }
    }

    #[test]
    fn fpatan_quadrants() {
        for (y, x) in [(1.0, 1.0), (1.0, -1.0), (-1.0, -1.0), (-3.0, 7.0), (0.0, -5.0), (5.0, 0.0), (0.0, 0.0)] {
            let a = fpatan(y, x).to_f64();
            assert!((a - f64::atan2(y, x)).abs() <= 2e-16, "atan2({y},{x}) = {a}");
        }
    }

    #[test]
    fn double_double_is_precise() {
        // sin(pi/6) = 0.5 exactly; the double-double error must be far below 2^-64.
        let pi6 = Ext { hi: PIO2_1, lo: PIO2_2 }.div_f(3.0);
        let s = fsin_ext(pi6);
        assert!((s.hi - 0.5 + s.lo).abs() < 1e-25, "{s:?}");
    }

    #[test]
    fn to_f32_rounds_once() {
        // 1 + 2^-24 is halfway between 1.0f and 1.0f + 2^-23: ties go to even (1.0),
        // unless the low part says the true value is above or below.
        let mid = 1.0 + 2f64.powi(-24);
        assert_eq!(Ext { hi: mid, lo: 0.0 }.to_f32(), 1.0);
        assert_eq!(Ext { hi: mid, lo: 1e-30 }.to_f32(), 1.0 + 2f32.powi(-23));
        assert_eq!(Ext { hi: mid, lo: -1e-30 }.to_f32(), 1.0);
        assert_eq!(Ext { hi: -mid, lo: -1e-30 }.to_f32(), -(1.0 + 2f32.powi(-23)));
        assert_eq!(Ext { hi: 0.3, lo: 1e-30 }.to_f32(), 0.3f32);
    }

    #[test]
    fn ftol_truncates_like_msvcrt() {
        assert_eq!(ftol(2.9), 2);
        assert_eq!(ftol(-2.9), -2);
        assert_eq!(ftol(4294967296.0 + 5.0), 5); // low 32 bits of the 64-bit result
        assert_eq!(ftol(f64::NAN), 0);
    }

    #[test]
    fn round64_keeps_64_bits() {
        let one = Ext { hi: 1.0, lo: 2f64.powi(-63) * 0.75 };
        assert_eq!(one.round64(), Ext { hi: 1.0, lo: 2f64.powi(-63) });
        let tie = Ext { hi: 1.0, lo: 2f64.powi(-64) };
        assert_eq!(tie.round64(), Ext { hi: 1.0, lo: 0.0 }); // ties to even
        // Below a power of two the spacing halves.
        let under = Ext { hi: 1.0, lo: -2f64.powi(-64) * 1.25 };
        assert_eq!(under.round64(), Ext { hi: 1.0, lo: -2f64.powi(-64) });
        assert_eq!(round_float(2.5), 3);
        assert_eq!(round_float(-2.5), -3);
        assert_eq!(round_float(0.0), 0);
    }
}
