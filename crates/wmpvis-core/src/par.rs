//! Work spread over threads: [`run`] calls a job for each index of a range, on up
//! to [`threads`] threads, and returns when every call has.
//!
//! Natively that is `std::thread::scope`. In the page's threaded build
//! (`wasm32-wasip1-threads`, compiled with `--cfg wmpvis_threads`: see
//! `.cargo/config.toml`) the threads are web workers started once
//! ([`start`]), which wait for jobs; the page's main thread takes part in each job
//! and then spins until the helpers are done, because a browser's main thread may
//! not block (a wait there traps). For the same reason nothing here, or in the
//! work it runs, may take a lock that sleeps: [`Spin`] is the lock to use.
//!
//! The results never depend on the number of threads (each band of rows, each
//! item, is computed alike whoever computes it).

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, Ordering};

/// How many threads to spread work over: natively the machine's, up to 12
/// (`WMPVIS_THREADS` caps it; 1 times the single-threaded browser build); in the
/// threaded wasm, the helpers [`start`] began, plus the caller; otherwise 1.
pub fn threads() -> usize {
    #[cfg(not(target_arch = "wasm32"))]
    {
        static CAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *CAP.get_or_init(|| {
            let env = std::env::var("WMPVIS_THREADS").ok().and_then(|v| v.parse().ok());
            env.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()).min(12)).max(1)
        })
    }
    #[cfg(wmpvis_threads)]
    {
        pool::HELPERS.load(Ordering::Relaxed) + 1
    }
    #[cfg(all(target_arch = "wasm32", not(wmpvis_threads)))]
    {
        1
    }
}

/// Starts `n - 1` helper threads (the threaded wasm; once, the first call counts),
/// so that work is spread over `n`. Returns how many there are. Natively and in the
/// single-threaded wasm this does nothing (0).
pub fn start(n: usize) -> usize {
    #[cfg(wmpvis_threads)]
    {
        pool::start(n.saturating_sub(1))
    }
    #[cfg(not(wmpvis_threads))]
    {
        let _ = n;
        0
    }
}

/// A helper thread died (its worker trapped): [`run`] panics instead of waiting
/// for it forever. Called by the page.
pub fn helper_failed() {
    #[cfg(wmpvis_threads)]
    pool::FAILED.store(true, Ordering::SeqCst);
}

/// `job(i)` for every `i` in `0..n`, each once, on up to `max_threads` threads
/// (and no more than [`threads`]); returns when all have returned. Indices are
/// handed out in order.
pub fn run(n: usize, max_threads: usize, job: &(dyn Fn(usize) + Sync)) {
    let t = threads().min(max_threads).min(n);
    if t <= 1 {
        (0..n).for_each(job);
    } else {
        spread(t, n, job);
    }
}

/// [`run`] on `t` > 1 threads.
#[allow(unused_variables)]
fn spread(t: usize, n: usize, job: &(dyn Fn(usize) + Sync)) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= n {
                    break;
                }
                job(i);
            }
        };
        std::thread::scope(|s| {
            for _ in 1..t {
                s.spawn(work);
            }
            work();
        });
    }
    #[cfg(wmpvis_threads)]
    pool::run(n, job);
    #[cfg(all(target_arch = "wasm32", not(wmpvis_threads)))]
    unreachable!("one thread");
}

/// Runs `f(first_row, band)` over bands of `buf`'s rows (`w` long), at least
/// `min_rows` rows a band, on [`threads`] threads.
pub fn bands<T: Send>(buf: &mut [T], w: usize, min_rows: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    let h = buf.len() / w.max(1);
    let n = threads().min(h / min_rows.max(1)).max(1);
    if n <= 1 {
        return f(0, buf);
    }
    let per = h.div_ceil(n);
    let cells: Vec<Spin<&mut [T]>> = buf.chunks_mut(per * w).map(Spin::new).collect();
    run(cells.len(), usize::MAX, &|k| cells[k].with(|band| f(k * per, band)));
}

/// `f(k, item)` for each of `items`, on up to `max_threads` threads taking them in turn.
pub fn each<T: Send>(items: &mut [T], max_threads: usize, f: impl Fn(usize, &mut T) + Sync) {
    let cells: Vec<Spin<&mut T>> = items.iter_mut().map(Spin::new).collect();
    run(cells.len(), max_threads, &|k| cells[k].with(|v| f(k, v)));
}

/// A lock that spins instead of sleeping (see the module): for data threads touch
/// briefly, or not at the same time at all.
pub struct Spin<T> {
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: the value is only reached through `with`, which holds the lock.
unsafe impl<T: Send> Sync for Spin<T> {}

impl<T> Spin<T> {
    pub const fn new(value: T) -> Self {
        Self { locked: AtomicBool::new(false), value: UnsafeCell::new(value) }
    }

    /// `f` with the value, the lock held (released even if `f` panics).
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        while self.locked.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            std::hint::spin_loop();
        }
        struct Unlock<'a>(&'a AtomicBool);
        impl Drop for Unlock<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _unlock = Unlock(&self.locked);
        // SAFETY: the lock is held until `_unlock` drops.
        f(unsafe { &mut *self.value.get() })
    }
}

impl<T: Default> Default for Spin<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

/// The threaded wasm's helpers. A job is published as a ticket (generation, count,
/// next index) that threads claim indices from with compare-and-swap, so a thread
/// late for one job can never claim from the next; the main thread publishes the
/// next only after every index of this one is done.
#[cfg(wmpvis_threads)]
mod pool {
    use super::Spin;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
    use std::thread::Thread;

    pub static HELPERS: AtomicUsize = AtomicUsize::new(0);
    pub static FAILED: AtomicBool = AtomicBool::new(false);
    /// Bumped for each job; the helpers park until it changes (unparking only wakes
    /// a thread, never waits, so the main thread may do it).
    static GEN: AtomicU32 = AtomicU32::new(0);
    static THREADS: Spin<Vec<Thread>> = Spin::new(Vec::new());
    /// Generation (24 bits), count (20), next index (20).
    static TICKET: AtomicU64 = AtomicU64::new(0);
    /// Address of the current job's `&dyn Fn`, on the main thread's stack.
    static JOB: AtomicUsize = AtomicUsize::new(0);
    static DONE: AtomicUsize = AtomicUsize::new(0);
    /// A job is running (a job's own work runs nested calls in order).
    static BUSY: AtomicBool = AtomicBool::new(false);
    static STARTED: AtomicBool = AtomicBool::new(false);

    const MASK: u64 = (1 << 20) - 1;

    fn ticket(g: u32, n: usize, next: usize) -> u64 {
        (u64::from(g) << 40) | ((n as u64 & MASK) << 20) | (next as u64 & MASK)
    }

    pub fn start(helpers: usize) -> usize {
        if !STARTED.swap(true, Ordering::SeqCst) {
            for _ in 0..helpers {
                let Ok(h) = std::thread::Builder::new().name("wmpvis helper".into()).spawn(helper) else { break };
                THREADS.with(|t| t.push(h.thread().clone()));
                HELPERS.fetch_add(1, Ordering::SeqCst);
            }
        }
        HELPERS.load(Ordering::SeqCst)
    }

    fn helper() {
        let mut seen = 0;
        loop {
            let g = GEN.load(Ordering::Acquire);
            if g != seen {
                seen = g;
                work(g);
            }
            std::thread::park();
        }
    }

    /// Claims and runs indices of job `g` until there are none left.
    fn work(g: u32) {
        loop {
            let t = TICKET.load(Ordering::Acquire);
            let (tg, n, i) = ((t >> 40) as u32, ((t >> 20) & MASK) as usize, (t & MASK) as usize);
            if tg != g || i >= n {
                return;
            }
            if TICKET.compare_exchange_weak(t, t + 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
                continue;
            }
            // SAFETY: index `i` of job `g` is claimed, so the main thread is still in
            // `run` for this job (it waits for every index): the `&dyn Fn` it
            // published lives until then.
            let job = unsafe { *(JOB.load(Ordering::Acquire) as *const &(dyn Fn(usize) + Sync)) };
            job(i);
            DONE.fetch_add(1, Ordering::Release);
        }
    }

    pub fn run(n: usize, job: &(dyn Fn(usize) + Sync)) {
        if n as u64 > MASK || BUSY.swap(true, Ordering::Acquire) {
            return (0..n).for_each(job);
        }
        let g = GEN.load(Ordering::Relaxed).wrapping_add(1) & 0xff_ffff;
        JOB.store(&job as *const &(dyn Fn(usize) + Sync) as usize, Ordering::Relaxed);
        DONE.store(0, Ordering::Relaxed);
        TICKET.store(ticket(g, n, 0), Ordering::Release);
        GEN.store(g, Ordering::Release);
        THREADS.with(|t| t.iter().for_each(Thread::unpark));
        work(g);
        // Spin, never wait: this may be the browser's main thread.
        while DONE.load(Ordering::Acquire) < n {
            assert!(!FAILED.load(Ordering::Relaxed), "a helper thread failed");
            std::hint::spin_loop();
        }
        BUSY.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn every_index_once() {
        for n in [0, 1, 2, 7, 100] {
            let hits: Vec<AtomicUsize> = (0..n).map(|_| AtomicUsize::new(0)).collect();
            run(n, usize::MAX, &|i| {
                hits[i].fetch_add(1, Ordering::Relaxed);
            });
            assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1), "n = {n}");
        }
    }

    #[test]
    fn bands_cover_every_row_once() {
        let (w, h) = (5, 301);
        let mut buf = vec![0u32; w * h];
        bands(&mut buf, w, 8, |y0, band| {
            for (k, v) in band.iter_mut().enumerate() {
                *v += (y0 * w + k) as u32 + 1;
            }
        });
        assert!(buf.iter().enumerate().all(|(i, &v)| v == i as u32 + 1));
        let mut items = vec![0usize; 37];
        each(&mut items, 4, |k, v| *v += k + 1);
        assert!(items.iter().enumerate().all(|(k, &v)| v == k + 1));
    }
}
