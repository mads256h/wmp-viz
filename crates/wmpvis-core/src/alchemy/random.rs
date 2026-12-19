//! Alchemy's random helpers (mpvis.dll `RandLong`, `RandDouble`, …).
//! See `docs/re/alchemy-core.md` §4.

use crate::Rand;

/// `SafeMod` (0x4b0dabe1): `a % m`, or 0 when `m < 1`.
#[inline]
pub fn safe_mod(a: i32, m: i32) -> i32 {
    if m < 1 { 0 } else { a % m }
}

/// `RandLong` (0x4b0dac16): uniform-ish integer in `lo..=hi`.
#[inline]
pub fn rand_long(rng: &mut dyn Rand, lo: i32, hi: i32) -> i32 {
    safe_mod(rng.rand(), hi - lo + 1) + lo
}

/// `RandLongBiasLow` (0x4b0dac56): the minimum of `n` draws, starting from `hi`.
pub fn rand_long_bias_low(rng: &mut dyn Rand, lo: i32, hi: i32, n: i32) -> i32 {
    let mut r = hi;
    for _ in 0..n {
        r = r.min(rand_long(rng, lo, hi));
    }
    r
}

/// `RandDouble` (0x4b0dabb5): `(b - a) * rand() / 32767 + a`, in this operation order.
#[inline]
pub fn rand_double(rng: &mut dyn Rand, a: f64, b: f64) -> f64 {
    (b - a) * rng.rand() as f64 * 3.051850947599719e-05 + a
}
