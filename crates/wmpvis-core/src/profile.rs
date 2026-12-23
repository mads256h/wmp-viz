//! Stage timers for `visbench` (feature `profile`): `let _t = profile::span("blur");`
//! times the rest of the scope. Without the feature a span is nothing and costs
//! nothing (and wasm, which has no clock in `std`, never sees one).
//!
//! Spans may nest (a map build that upsamples), so their times overlap.

#[cfg(feature = "profile")]
mod imp {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Instant;

    static TOTALS: Mutex<Option<HashMap<&'static str, (f64, u64)>>> = Mutex::new(None);

    pub struct Span(&'static str, Instant);

    pub fn span(name: &'static str) -> Span {
        Span(name, Instant::now())
    }

    impl Drop for Span {
        fn drop(&mut self) {
            let ms = self.1.elapsed().as_secs_f64() * 1e3;
            let mut t = TOTALS.lock().unwrap();
            let e = t.get_or_insert_with(HashMap::new).entry(self.0).or_default();
            e.0 += ms;
            e.1 += 1;
        }
    }

    pub fn take() -> Vec<(&'static str, f64, u64)> {
        let mut v: Vec<_> =
            TOTALS.lock().unwrap().take().unwrap_or_default().into_iter().map(|(k, (ms, n))| (k, ms, n)).collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        v
    }
}

#[cfg(not(feature = "profile"))]
mod imp {
    pub struct Span;

    #[inline(always)]
    pub fn span(_name: &'static str) -> Span {
        Span
    }

    pub fn take() -> Vec<(&'static str, f64, u64)> {
        Vec::new()
    }
}

/// Times the rest of the scope it is bound in (with the `profile` feature).
pub use imp::{Span, span};

/// Every stage's total time in ms and count since the last call, slowest first
/// (empty without the `profile` feature).
pub fn take() -> Vec<(&'static str, f64, u64)> {
    imp::take()
}
