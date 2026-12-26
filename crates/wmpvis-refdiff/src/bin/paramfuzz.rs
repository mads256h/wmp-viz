//! Sets random parameter values (`wmpvis_core::params`) on every visualization and
//! renders, to find values that crash, hang or blow up memory.
//!
//!     paramfuzz [--rounds N] [--frames F] [--seed S] [--vis ID]
//!     paramfuzz --vis ID --case SEED [--frames F]     (one round again)
//!
//! Each round: a visualization, a random preset, size, mode (original, enhanced,
//! unlocked), then a few random values (in range, far out of it, infinities, 0)
//! and frames of the synthetic signal, with preset switches, resizes and values
//! set between frames. A panic is reported with the round's seed and the values
//! (`params::save`), and the next round goes on; a frame taking over 20 s stops
//! the run with the case. Exits 1 if any round failed.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use wmpvis_core::catalog::Kind;
use wmpvis_core::params::{self, Kind as PKind};
use wmpvis_core::{PlayState, TimedLevel, Visualization, synth};

/// xorshift64*.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// A value for `p`: mostly in its range, sometimes anything.
fn value(rng: &mut Rng, p: &params::Param, current: f64) -> f64 {
    const WILD: [f64; 14] = [
        0.0,
        -0.0,
        1.0,
        -1.0,
        1e-300,
        -1e-9,
        1e6,
        -1e6,
        1e300,
        -1e300,
        f64::INFINITY,
        f64::NEG_INFINITY,
        255.0,
        65536.0,
    ];
    if rng.below(4) == 0 {
        return WILD[rng.below(WILD.len() as u64) as usize];
    }
    match &p.kind {
        PKind::Float { min, max } if min < max => min + (max - min) * rng.unit() * 1.2 - (max - min) * 0.1,
        PKind::Float { .. } => {
            let scale = current.abs().max(1.0) * 4.0;
            (rng.unit() * 2.0 - 1.0) * scale
        }
        PKind::Int { min, max } => (*min + rng.below((max - min + 1) as u64) as i64) as f64,
        PKind::Bool => rng.below(2) as f64,
        PKind::Color => rng.below(1 << 24) as f64,
        PKind::Choice(names) => rng.below(names.len() as u64) as f64,
    }
}

/// Sets `n` random parameters.
fn poke(rng: &mut Rng, vis: &mut dyn Visualization, n: usize) {
    for _ in 0..n {
        let list = vis.params();
        if list.is_empty() {
            return;
        }
        let i = rng.below(list.len() as u64) as usize;
        let v = value(rng, &list[i], vis.param(i).unwrap_or(0.0));
        vis.set_param(i, v);
    }
}

const SIZES: [(usize, usize); 7] = [(320, 240), (97, 61), (1, 1), (2, 300), (1280, 720), (384, 288), (641, 17)];

struct Case {
    kind: Kind,
    seed: u64,
}

fn round(kind: Kind, seed: u64, frames: usize, levels: &[TimedLevel], status: &Mutex<String>, log: bool) {
    let say = |s: String| {
        if log {
            eprintln!("{s}");
        }
    };
    let mut rng = Rng(seed | 1);
    let mut vis = kind.create(rng.next() as u32, 0);
    let presets = vis.preset_names().len().max(1);
    vis.select_preset(rng.below(presets as u64) as usize);
    let (w, h) = SIZES[rng.below(SIZES.len() as u64) as usize];
    let mode = rng.below(3);
    vis.set_enhanced(mode > 0);
    if mode == 2 {
        vis.set_step([0.2, 0.25, 0.5, 30.0 / 144.0][rng.below(4) as usize]);
    }
    vis.resize(w, h);
    say(format!("preset {} size {w}x{h} mode {mode}", vis.current_preset()));
    if vis.resolutions().len() > 1 {
        vis.set_resolution(rng.below(vis.resolutions().len() as u64) as usize);
    }
    let n = 1 + rng.below(12) as usize;
    poke(&mut rng, vis.as_mut(), n);
    for f in 0..frames {
        match rng.below(40) {
            0 => {
                vis.select_preset(rng.below(presets as u64) as usize);
                say(format!("frame {f}: preset {}", vis.current_preset()));
            }
            1 => {
                let (w, h) = SIZES[rng.below(SIZES.len() as u64) as usize];
                vis.resize(w, h);
                say(format!("frame {f}: size {w}x{h}"));
            }
            2..=5 => {
                let n = 1 + rng.below(3) as usize;
                poke(&mut rng, vis.as_mut(), n)
            }
            6 => {
                // A saved set of values loaded back.
                let text = params::save(vis.as_ref());
                params::load(vis.as_mut(), &text);
            }
            _ => {}
        }
        let mut l = levels[f % levels.len()].clone();
        l.state = match rng.below(30) {
            0 => PlayState::Paused,
            1 => PlayState::Stopped,
            _ => PlayState::Playing,
        };
        if l.state != PlayState::Playing {
            say(format!("frame {f}: {:?}", l.state));
        }
        *status.lock().unwrap() = format!("frame {f}: {}", params::save(vis.as_ref()).replace('\n', " "));
        let t = Instant::now();
        vis.render(&l);
        let ms = t.elapsed().as_secs_f64() * 1e3;
        // A frame this slow freezes the window: as good as a failure.
        if ms > 1000.0 {
            panic!("slow frame: {ms:.0} ms");
        }
        let _ = vis.frame().pixels().len();
        vis.idle();
    }
}

fn main() {
    let mut rounds = 200usize;
    let mut frames = 120usize;
    let mut seed = 1u64;
    let mut only: Option<Kind> = None;
    let mut case: Option<u64> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut v = || args.next().expect("value");
        match a.as_str() {
            "--rounds" => rounds = v().parse().expect("--rounds"),
            "--frames" => frames = v().parse().expect("--frames"),
            "--seed" => seed = v().parse().expect("--seed"),
            "--vis" => only = Some(Kind::from_id(&v()).expect("--vis")),
            "--case" => case = Some(v().parse().expect("--case")),
            _ => {
                eprintln!("usage: paramfuzz [--rounds N] [--frames F] [--seed S] [--vis ID]");
                std::process::exit(2);
            }
        }
    }
    let levels = synth::levels(300);
    let kinds: Vec<Kind> = Kind::ALL.into_iter().filter(|&k| k != Kind::Scope && only.is_none_or(|o| o == k)).collect();
    // Panics are reported per round, not printed by the hook.
    let message = Arc::new(Mutex::new(String::new()));
    {
        let m = message.clone();
        std::panic::set_hook(Box::new(move |info| {
            let loc = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
            let msg = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_default();
            *m.lock().unwrap() = format!("{msg} at {loc}");
        }));
    }
    // A watchdog: a frame that takes too long stops the run.
    let status = Arc::new(Mutex::new(String::new()));
    let beat = Arc::new(AtomicU64::new(0));
    let (_stop, stopped) = mpsc::channel::<()>();
    {
        let (status, beat) = (status.clone(), beat.clone());
        std::thread::spawn(move || {
            let mut last = (u64::MAX, Instant::now());
            loop {
                if stopped.recv_timeout(Duration::from_secs(1)) != Err(mpsc::RecvTimeoutError::Timeout) {
                    return;
                }
                let b = beat.load(Ordering::Relaxed);
                if b != last.0 {
                    last = (b, Instant::now());
                } else if last.1.elapsed() > Duration::from_secs(20) {
                    eprintln!("HANG in round {b}: {}", status.lock().unwrap());
                    // abort: under a debugger, the stuck thread can be seen.
                    std::process::abort();
                }
            }
        });
    }
    if let Some(s) = case {
        // The default report, with RUST_BACKTRACE's backtrace.
        let _ = std::panic::take_hook();
        let kind = only.expect("--case needs --vis");
        round(kind, s, frames, &levels, &status, true);
        println!("round {s} of {}: fine", kind.id());
        return;
    }
    let mut failed: Vec<(Case, String)> = Vec::new();
    let t0 = Instant::now();
    for r in 0..rounds {
        for &kind in &kinds {
            let s = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add((r * kinds.len()) as u64 + kind as u64);
            beat.store(s, Ordering::Relaxed);
            let result = catch_unwind(AssertUnwindSafe(|| round(kind, s, frames, &levels, &status, false)));
            if result.is_err() {
                let msg = message.lock().unwrap().clone();
                let note = status.lock().unwrap().clone();
                eprintln!("PANIC {} seed {s}: {msg}\n  {note}", kind.id());
                failed.push((Case { kind, seed: s }, msg));
            }
        }
    }
    println!(
        "{} rounds × {} visualizations, {} frames each, in {:.0} s: {} failed",
        rounds,
        kinds.len(),
        frames,
        t0.elapsed().as_secs_f64(),
        failed.len()
    );
    // Distinct failures.
    let mut seen: Vec<&str> = Vec::new();
    for (c, msg) in &failed {
        let key = msg.rsplit(" at ").next().unwrap_or(msg);
        if !seen.contains(&key) {
            seen.push(key);
            println!("  {key}: --vis {} --case {}\n    {msg}", c.kind.id(), c.seed);
        }
    }
    std::process::exit(if failed.is_empty() { 0 } else { 1 });
}
