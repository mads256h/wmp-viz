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

/// `a·b` exactly, as `p + e`. With hardware FMA the error term is one fused
/// multiply-add; without it (the baseline x86-64 target, WebAssembly) `mul_add` is a
/// slow software routine, so the error comes from Dekker's split product, which is
/// exact as well (for products far from overflow and underflow, as here).
#[inline]
fn two_prod(a: f64, b: f64) -> (f64, f64) {
    let p = a * b;
    #[cfg(target_feature = "fma")]
    {
        (p, a.mul_add(b, -p))
    }
    #[cfg(not(target_feature = "fma"))]
    {
        #[inline]
        fn split(a: f64) -> (f64, f64) {
            let t = 134217729.0 * a; // 2^27 + 1
            let hi = t - (t - a);
            (hi, a - hi)
        }
        let (ah, al) = split(a);
        let (bh, bl) = split(b);
        (p, ((ah * bh - p) + ah * bl + al * bh) + al * bl)
    }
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

    #[cfg(test)]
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

    /// `fadd` of two register values, rounded to `f64`.
    #[inline]
    pub fn fadd_ext(self, o: Ext) -> f64 {
        self.add(o).to_f64()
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

// sin(k/64) and cos(k/64), k = 0..=51, as double-doubles.
const SC_TABLE: [(Ext, Ext); 52] = [
    (Ext { hi: 0.0, lo: 0.0 }, Ext { hi: 1.0, lo: 0.0 }),
    (
        Ext { hi: 0.015624364224883372, lo: -1.2650937552759816e-19 },
        Ext { hi: 0.9998779321710066, lo: 3.216122229972341e-17 },
    ),
    (
        Ext { hi: 0.03124491398532608, lo: -1.562781562225433e-18 },
        Ext { hi: 0.9995117584851364, lo: -3.418806487972947e-17 },
    ),
    (
        Ext { hi: 0.04685783574813424, lo: -2.3419368365610254e-18 },
        Ext { hi: 0.9989015683384429, lo: -2.1425557800399754e-17 },
    ),
    (
        Ext { hi: 0.0624593178423802, lo: -2.040259504585711e-18 },
        Ext { hi: 0.9980475107000991, lo: 3.3232291674141346e-17 },
    ),
    (
        Ext { hi: 0.07804555138996731, lo: -5.449443782005793e-18 },
        Ext { hi: 0.9969497940760287, lo: -1.2467075728553626e-17 },
    ),
    (
        Ext { hi: 0.09361273123551289, lo: 1.4628632005878733e-18 },
        Ext { hi: 0.9956086864580017, lo: 3.312922430932991e-17 },
    ),
    (
        Ext { hi: 0.10915705687532236, lo: 6.6284699502736666e-18 },
        Ext { hi: 0.9940245152582091, lo: 1.3287985046260087e-17 },
    ),
    (
        Ext { hi: 0.12467473338522769, lo: -2.925947496057858e-18 },
        Ext { hi: 0.992197667229329, lo: 4.754870575189364e-17 },
    ),
    (
        Ext { hi: 0.1401619723470637, lo: -9.946847113883478e-18 },
        Ext { hi: 0.9901285883701071, lo: -4.589906353553811e-18 },
    ),
    (
        Ext { hi: 0.15561499277355603, lo: 8.886053372342288e-18 },
        Ext { hi: 0.9878177838164719, lo: 4.91917302237681e-17 },
    ),
    (
        Ext { hi: 0.17103002203139503, lo: -9.954774726452923e-18 },
        Ext { hi: 0.9852658177182139, lo: -4.925721262944555e-17 },
    ),
    (
        Ext { hi: 0.18640329676226988, lo: 2.3493796901281573e-18 },
        Ext { hi: 0.9824733131012553, lo: -3.919920375420088e-17 },
    ),
    (
        Ext { hi: 0.2017310638016388, lo: 5.587232815460113e-18 },
        Ext { hi: 0.9794409517155483, lo: 1.3108769521526758e-17 },
    ),
    (
        Ext { hi: 0.21700958109501015, lo: 1.1170071073364376e-17 },
        Ext { hi: 0.9761694738686353, lo: -7.850690609285027e-18 },
    ),
    (
        Ext { hi: 0.23223511861151147, lo: -8.318080852687206e-18 },
        Ext { hi: 0.9726596782449127, lo: 2.3920264546490165e-17 },
    ),
    (
        Ext { hi: 0.24740395925452294, lo: -7.53102495590706e-18 },
        Ext { hi: 0.9689124217106447, lo: 5.071436662403936e-17 },
    ),
    (
        Ext { hi: 0.2625123997691533, lo: -2.2534597527902125e-17 },
        Ext { hi: 0.964928619104771, lo: -3.0345542681018625e-18 },
    ),
    (
        Ext { hi: 0.2775567516463363, lo: 1.7674070262791822e-17 },
        Ext { hi: 0.9607092430155619, lo: -2.807827063516729e-17 },
    ),
    (
        Ext { hi: 0.29253334202332754, lo: 7.516944930327352e-18 },
        Ext { hi: 0.9562553235431753, lo: -3.148450868841629e-17 },
    ),
    (
        Ext { hi: 0.30743851458038085, lo: 1.1004366442765296e-19 },
        Ext { hi: 0.9515679480481722, lo: -3.8614834675674123e-17 },
    ),
    (
        Ext { hi: 0.3222686304333866, lo: 2.093773358126606e-17 },
        Ext { hi: 0.9466482608860534, lo: -3.911683334934152e-17 },
    ),
    (
        Ext { hi: 0.33702006902225307, lo: 1.0312279860787216e-17 },
        Ext { hi: 0.9414974631278811, lo: -4.8523830236797095e-18 },
    ),
    (
        Ext { hi: 0.3516892289948141, lo: -2.5616208736069942e-17 },
        Ext { hi: 0.9361168122670553, lo: -5.2350302039683216e-17 },
    ),
    (
        Ext { hi: 0.36627252908604757, lo: -9.938814562106524e-18 },
        Ext { hi: 0.9305076219123143, lo: 4.488760003328074e-18 },
    ),
    (
        Ext { hi: 0.38076640899239017, lo: 2.1372528646211374e-17 },
        Ext { hi: 0.924671261467036, lo: 5.5444125388034563e-17 },
    ),
    (
        Ext { hi: 0.39516733024093426, lo: -1.9613487871414228e-17 },
        Ext { hi: 0.9186091557949183, lo: -4.0564150104514996e-17 },
    ),
    (
        Ext { hi: 0.40947177705329507, lo: -5.679403000091266e-18 },
        Ext { hi: 0.9123227848721178, lo: 2.6349040211413332e-17 },
    ),
    (
        Ext { hi: 0.42367625720393803, lo: -2.331800700068871e-17 },
        Ext { hi: 0.9058136834259364, lo: 4.2864666490805214e-17 },
    ),
    (
        Ext { hi: 0.4377773028727551, lo: 7.64345629962023e-18 },
        Ext { hi: 0.8990834405601384, lo: 9.076951775075616e-18 },
    ),
    (
        Ext { hi: 0.4517714714916838, lo: -8.234073942098903e-18 },
        Ext { hi: 0.8921336993669944, lo: 2.3160655211380166e-17 },
    ),
    (
        Ext { hi: 0.46565534658516017, lo: 1.459870391051426e-17 },
        Ext { hi: 0.8849661565261433, lo: -7.690557775987357e-18 },
    ),
    (
        Ext { hi: 0.479425538604203, lo: -5.103969860556013e-18 },
        Ext { hi: 0.8775825618903728, lo: -4.2623149864279997e-17 },
    ),
    (
        Ext { hi: 0.49307868575392305, lo: 5.605083973871755e-18 },
        Ext { hi: 0.8699847180584174, lo: 1.657385110740923e-17 },
    ),
    (
        Ext { hi: 0.5066114548142574, lo: -3.269413423618168e-17 },
        Ext { hi: 0.8621744799348805, lo: 4.4132427578105805e-18 },
    ),
    (
        Ext { hi: 0.520020541953727, lo: -3.983266745698455e-17 },
        Ext { hi: 0.8541537542773854, lo: 5.420565102675286e-18 },
    ),
    (
        Ext { hi: 0.5333026735360201, lo: 5.129318115032044e-17 },
        Ext { hi: 0.8459244992310679, lo: 1.549506647350329e-17 },
    ),
    (
        Ext { hi: 0.5464546069192036, lo: 8.399754840929507e-18 },
        Ext { hi: 0.8374887238505236, lo: 4.3337026043948396e-17 },
    ),
    (
        Ext { hi: 0.5594731312473669, lo: 1.575565514488728e-17 },
        Ext { hi: 0.8288484876093257, lo: 1.1163935406617444e-17 },
    ),
    (
        Ext { hi: 0.5723550682345072, lo: 2.6575872357215316e-17 },
        Ext { hi: 0.820005899897234, lo: -3.912431748209128e-17 },
    ),
    (
        Ext { hi: 0.5850972729404622, lo: -5.4883972461161805e-17 },
        Ext { hi: 0.8109631195052179, lo: -3.091333486122179e-17 },
    ),
    (
        Ext { hi: 0.5976966345387015, lo: 5.450323593054385e-17 },
        Ext { hi: 0.8017223540984184, lo: 4.0134533311087014e-17 },
    ),
    (
        Ext { hi: 0.6101500770757914, lo: -1.479826990758988e-17 },
        Ext { hi: 0.7922858596771786, lo: -2.9049779312834576e-17 },
    ),
    (
        Ext { hi: 0.6224545602223437, lo: -6.049035765709707e-18 },
        Ext { hi: 0.7826559400262728, lo: -1.474071641211487e-17 },
    ),
    (
        Ext { hi: 0.6346070800152693, lo: -3.4568582392624965e-17 },
        Ext { hi: 0.7728349461524715, lo: 4.231014921891023e-17 },
    ),
    (
        Ext { hi: 0.6466046695911524, lo: 4.567647714393289e-19 },
        Ext { hi: 0.7628252757105762, lo: 1.6672995021546628e-17 },
    ),
    (
        Ext { hi: 0.6584443999105676, lo: -3.7736386700306717e-17 },
        Ext { hi: 0.7526293724180665, lo: -1.2970993013150526e-17 },
    ),
    (
        Ext { hi: 0.6701233804731629, lo: 6.183536725574959e-18 },
        Ext { hi: 0.7422497254585013, lo: -1.2339303604869521e-17 },
    ),
    (
        Ext { hi: 0.6816387600233341, lo: 4.410467313197903e-17 },
        Ext { hi: 0.7316888688738209, lo: -1.0475824306512768e-17 },
    ),
    (
        Ext { hi: 0.692987727246318, lo: -5.3543290798909455e-17 },
        Ext { hi: 0.7209493809456964, lo: 3.494986701478816e-17 },
    ),
    (
        Ext { hi: 0.7041675114545337, lo: -3.94095700584825e-17 },
        Ext { hi: 0.7100338835660797, lo: 1.505272211891291e-17 },
    ),
    (
        Ext { hi: 0.7151753832640076, lo: -1.466099578328228e-17 },
        Ext { hi: 0.6989450415971057, lo: -5.5261332036460915e-18 },
    ),
];

/// sin and cos for |r| <= pi/4 in double-double: r = k/64 + h with |h| <= 1/128,
/// sin and cos of k/64 from the table, of h by Taylor series, then the angle-sum
/// formulas. In the series (to h^13 and h^12; the next terms are below 2^-110)
/// only the leading coefficients need double-double: the inner terms are at most
/// 2^-26 of the result, so `f64` keeps them accurate to ~2^-79, as needed.
fn sin_cos_reduced(r: Ext) -> (Ext, Ext) {
    let k = (r.hi * 64.0).round();
    let h = r.add(Ext::from_f64(-k / 64.0));
    let h2 = h.mul(h);
    let t = h2.hi;
    // sin h = h + h^3 (-1/3! + h^2 (1/5! + h^2 u)).
    let u =
        -1.984126984126984e-4 + t * (2.7557319223985893e-6 + t * (-2.505210838544172e-8 + t * 1.6059043836821613e-10));
    let r5 = Ext { hi: 0.008333333333333333, lo: 1.1564823173178714e-19 }.add(Ext::from_f64(t * u));
    let q3 = Ext { hi: -0.16666666666666666, lo: -9.25185853854297e-18 }.add(h2.mul(r5));
    let sh = h.add(h.mul(h2).mul(q3));
    // cos h = 1 + h^2 (-1/2 + h^2 (1/4! + h^2 (-1/6! + h^2 v))).
    let v = 2.48015873015873e-5 + t * (-2.755731922398589e-7 + t * (2.08767569878681e-9 + t * -1.1470745597729725e-11));
    let r6 = Ext { hi: -0.001388888888888889, lo: 5.300543954373577e-20 }.add(Ext::from_f64(t * v));
    let r4 = Ext { hi: 0.041666666666666664, lo: 2.3129646346357427e-18 }.add(h2.mul(r6));
    let q2 = Ext::from_f64(-0.5).add(h2.mul(r4));
    let ch = Ext::from_f64(1.0).add(h2.mul(q2));
    let (sk, ck) = SC_TABLE[k.abs() as usize];
    let sk = if k < 0.0 { sk.neg() } else { sk };
    (sk.mul(ch).add(ck.mul(sh)), ck.mul(ch).add(sk.mul(sh).neg()))
}

/// 2^63: from here fsin, fcos and fptan leave their operand as it is.
const TWO_63: f64 = (1u64 << 63) as f64;

fn sin_cos(x: Ext) -> (Ext, Ext) {
    // x87: an infinity is an invalid operand (NaN); a magnitude of 2^63 or more is
    // out of range and left as it is (C2 set). Between 2^31 and that the reduction
    // here is not exact: an approximation, the same everywhere. (Parameters set in a
    // panel reach these; the originals' values do not.)
    if !x.hi.is_finite() {
        let n = Ext::from_f64(f64::NAN);
        return (n, n);
    }
    if x.hi.abs() >= TWO_63 {
        return (x, x);
    }
    if x.hi.abs() >= 2147483648.0 {
        return sin_cos(Ext::from_f64(x.hi % core::f64::consts::TAU));
    }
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

/// `fsin` and `fcos` of the same 53-bit value, computed together.
pub fn fsin_fcos(x: f64) -> (Ext, Ext) {
    let (s, c) = sin_cos(Ext::from_f64(x));
    (s.round64(), c.round64())
}

/// `fptan` of a 53-bit value: the tangent (the 1.0 it also pushes is left out).
pub fn fptan(x: f64) -> Ext {
    // Out of range (see `sin_cos`): the operand stays.
    if x.abs() >= TWO_63 {
        return Ext::from_f64(x);
    }
    let (s, c) = sin_cos(Ext::from_f64(x));
    s.div(c).round64()
}

/// `fpatan` with `ST1 = y`, `ST0 = x`: `atan2(y, x)` in (-pi, pi].
pub fn fpatan(y: f64, x: f64) -> Ext {
    if y == 0.0 && x == 0.0 {
        return Ext::from_f64(if x.is_sign_negative() { core::f64::consts::PI.copysign(y) } else { y });
    }
    // One Newton step from a double-precision estimate t: the error e = tan⁻¹ of
    // (y cos t − x sin t) / (x cos t + y sin t). e is ~2^-53, so the numerator needs
    // double-double (it cancels) but the denominator and the quotient do not, and
    // e³/3 is far below the 64-bit result.
    let t = y.atan2(x);
    let (s, c) = sin_cos(Ext::from_f64(t));
    let num = c.mul_f(y).add(s.mul_f(x).neg());
    let den = c.hi * x + s.hi * y;
    Ext::from_f64(t).add(Ext::from_f64(num.to_f64() / den)).round64()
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

    // The straightforward versions the fast ones replace.
    /// Taylor series of sin and cos for |r| <= pi/4, in double-double.
    fn sin_cos_reduced_ref(r: Ext) -> (Ext, Ext) {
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

    fn sin_cos_ref(x: Ext) -> (Ext, Ext) {
        let (r, q) = reduce(x);
        let (s, c) = sin_cos_reduced_ref(r);
        match q {
            0 => (s, c),
            1 => (c, s.neg()),
            2 => (s.neg(), c.neg()),
            _ => (c.neg(), s),
        }
    }

    fn fpatan_ref(y: f64, x: f64) -> Ext {
        let mut t = Ext::from_f64(y.atan2(x));
        for _ in 0..3 {
            let (s, c) = sin_cos_ref(t);
            let num = c.mul_f(y).add(s.mul_f(x).neg());
            let den = c.mul_f(x).add(s.mul_f(y));
            t = t.add(num.div(den));
        }
        t.round64()
    }

    #[test]
    fn fast_paths_match_reference() {
        let mut rng = crate::MsvcRand::with_seed(12345);
        let mut next = || crate::Rand::rand(&mut rng) as f64;
        for i in 0..200_000 {
            let x = (next() * 32768.0 + next()) / (1u64 << 30) as f64 * 40.0 - 20.0 + i as f64 * 1e-9;
            let (s, c) = fsin_fcos(x);
            let (rs, rc) = sin_cos_ref(Ext::from_f64(x));
            assert_eq!((s, c), (rs.round64(), rc.round64()), "sin/cos({x})");
        }
        for dy in -300..300 {
            for dx in (-400..400).step_by(3) {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (y, x) = (dy as f64, dx as f64);
                assert_eq!(fpatan(y, x), fpatan_ref(y, x), "atan2({y}, {x})");
            }
        }
    }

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
