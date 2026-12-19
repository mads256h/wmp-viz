//! Bit-exact Microsoft C runtime `rand()` / `srand()`.

/// A source of `rand()` values. Production code always uses [`MsvcRand`]; tests
/// substitute scripted sources to replay values recorded from the original DLL.
pub trait Rand {
    /// Next value in `0..=0x7fff`, like msvcrt's `rand()`.
    fn rand(&mut self) -> i32;
    /// Reseeds, like msvcrt's `srand()`.
    fn srand(&mut self, seed: u32);
}

/// msvcrt's linear congruential generator (`holdrand * 214013 + 2531011`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MsvcRand {
    holdrand: u32,
}

impl MsvcRand {
    /// A fresh thread's state: msvcrt starts `holdrand` at 1.
    pub const fn new() -> Self {
        Self { holdrand: 1 }
    }

    pub const fn with_seed(seed: u32) -> Self {
        Self { holdrand: seed }
    }

    /// Raw generator state, for tests and diagnostics.
    pub const fn state(&self) -> u32 {
        self.holdrand
    }
}

impl Default for MsvcRand {
    fn default() -> Self {
        Self::new()
    }
}

impl Rand for MsvcRand {
    #[inline]
    fn rand(&mut self) -> i32 {
        self.holdrand = self.holdrand.wrapping_mul(214013).wrapping_add(2531011);
        ((self.holdrand >> 16) & 0x7fff) as i32
    }

    fn srand(&mut self, seed: u32) {
        self.holdrand = seed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_msvcrt_default_sequence() {
        // The well-known first values of rand() without srand() on MSVC.
        let mut r = MsvcRand::new();
        let v: Vec<i32> = (0..5).map(|_| r.rand()).collect();
        assert_eq!(v, [41, 18467, 6334, 26500, 19169]);
    }

    #[test]
    fn matches_harness_trace_after_srand() {
        // First values after srand(12345), as recorded by harness --trace-rand.
        let mut r = MsvcRand::new();
        r.srand(12345);
        let v: Vec<i32> = (0..4).map(|_| r.rand()).collect();
        assert_eq!(v, [7584, 19164, 25795, 22125]);
    }
}
