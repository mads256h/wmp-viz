//! Times every visualization's `render`: original mode at its own size, then enhanced
//! at each size given. Cycles through the presets (every 120 frames) so heavy and light
//! ones both count.
//!
//! ```text
//! visbench [--levels FILE.raw] [--frames N] [--markdown] [--vis ID] [--preset N] [WxH ...]
//! ```
//!
//! `--preset` keeps one preset instead of cycling. The input is `wmpvis_core::synth` (the same everywhere) unless `--levels` gives a
//! harness `levels.raw`. With `--features profile` it also prints each stage's time
//! per frame (`wmpvis_core::profile`; nested stages overlap). `WMPVIS_THREADS` caps
//! the threads. Timings depend on the machine: compare runs on the same one.
use std::time::Instant;
use wmpvis_core::catalog::Kind;
use wmpvis_core::{PlayState, TimedLevel, profile, synth};

struct Row {
    vis: &'static str,
    mode: String,
    size: (usize, usize),
    mean: f64,
    p50: f64,
    p99: f64,
    max: f64,
    stages: Vec<(&'static str, f64, u64)>,
}

fn main() {
    let mut levels_file = None;
    let mut frames = 600usize;
    let mut markdown = false;
    let mut only = None;
    let mut preset = None;
    let mut sizes = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--levels" => levels_file = args.next(),
            "--frames" => frames = args.next().and_then(|v| v.parse().ok()).expect("--frames N"),
            "--markdown" => markdown = true,
            "--vis" => only = args.next(),
            "--preset" => preset = Some(args.next().and_then(|v| v.parse().ok()).expect("--preset N")),
            "-h" | "--help" => {
                println!("visbench [--levels FILE.raw] [--frames N] [--markdown] [--vis ID] [--preset N] [WxH ...]");
                return;
            }
            s => {
                let (w, h) = s.split_once('x').expect("WxH");
                sizes.push((w.parse().expect("width"), h.parse().expect("height")));
            }
        }
    }
    let levels: Vec<TimedLevel> = match levels_file {
        Some(f) => {
            let raw = std::fs::read(&f).expect("levels file");
            (0..frames)
                .map(|i| {
                    let off = (i * 4096) % (raw.len() - 4096);
                    TimedLevel::from_raw(&raw[off..off + 4096], PlayState::Playing, i as i64 * 333_333)
                })
                .collect()
        }
        None => synth::levels(frames),
    };
    if markdown {
        println!("| visualization | mode | frame | mean ms | p50 | p99 | max |");
        println!("|---|---|---|---|---|---|---|");
    }
    for kind in Kind::ALL.into_iter().filter(|k| *k != Kind::Scope && only.as_deref().is_none_or(|o| o == k.id())) {
        for mode in std::iter::once(None).chain(sizes.iter().map(Some)) {
            let Some(row) = run(kind, mode.copied(), &levels, preset) else { continue };
            if markdown {
                println!(
                    "| {} | {} | {}×{} | {:.2} | {:.2} | {:.2} | {:.2} |",
                    row.vis, row.mode, row.size.0, row.size.1, row.mean, row.p50, row.p99, row.max
                );
            } else {
                println!(
                    "{:<10} {:<20} frame {:>4}x{:<4} mean {:7.2} ms  p50 {:7.2}  p99 {:7.2}  max {:7.2}",
                    row.vis, row.mode, row.size.0, row.size.1, row.mean, row.p50, row.p99, row.max
                );
                for (name, ms, n) in &row.stages {
                    println!(
                        "    {name:<24} {:7.2} ms/frame  ({n} calls, {:.3} ms each)",
                        ms / levels.len() as f64,
                        ms / *n as f64
                    );
                }
            }
        }
    }
}

fn run(kind: Kind, enhanced: Option<(usize, usize)>, levels: &[TimedLevel], preset: Option<usize>) -> Option<Row> {
    let mut v = kind.create(7, 0);
    let mode = match enhanced {
        None => {
            v.resize(384, 288);
            "original".to_string()
        }
        Some((w, h)) => {
            if !v.set_enhanced(true) {
                return None;
            }
            v.resize(w, h);
            format!("enhanced {w}x{h}")
        }
    };
    let presets = v.preset_names().len().max(1);
    profile::take();
    let mut t = Vec::with_capacity(levels.len());
    for (f, tl) in levels.iter().enumerate() {
        if f % 120 == 0 {
            v.select_preset(preset.unwrap_or(f / 120 * 5) % presets);
        }
        let s = Instant::now();
        v.render(tl);
        std::hint::black_box(v.frame());
        t.push(s.elapsed().as_secs_f64() * 1e3);
    }
    let stages = profile::take();
    t.sort_by(|a, b| a.total_cmp(b));
    Some(Row {
        vis: kind.id(),
        mode,
        size: (v.frame().width(), v.frame().height()),
        mean: t.iter().sum::<f64>() / t.len() as f64,
        p50: t[t.len() / 2],
        p99: t[t.len() * 99 / 100],
        max: t[t.len() - 1],
        stages,
    })
}
