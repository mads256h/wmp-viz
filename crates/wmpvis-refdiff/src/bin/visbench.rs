//! Times every visualization's render: `visbench LEVELS.raw [WxH ...]`.
//! Original mode at its own size, then enhanced at each size given. Cycles through
//! the presets (every 120 frames) so heavy and light ones both count.
use std::time::Instant;
use wmpvis_core::catalog::Kind;
use wmpvis_core::{PlayState, TimedLevel};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let raw = std::fs::read(&args[1]).expect("levels");
    let sizes: Vec<(usize, usize)> = args[2..]
        .iter()
        .map(|s| {
            let (w, h) = s.split_once('x').unwrap();
            (w.parse().unwrap(), h.parse().unwrap())
        })
        .collect();
    let frames = 600;
    let only = std::env::var("VIS").ok();
    for kind in Kind::ALL.into_iter().filter(|k| *k != Kind::Scope && only.as_deref().is_none_or(|o| o == k.id())) {
        for mode in std::iter::once(None).chain(sizes.iter().map(Some)) {
            let mut v = kind.create(7, 0);
            let label = match mode {
                None => {
                    v.resize(384, 288);
                    "original".to_string()
                }
                Some(&(w, h)) => {
                    if !v.set_enhanced(true) {
                        continue;
                    }
                    v.resize(w, h);
                    format!("enhanced {w}x{h}")
                }
            };
            let presets = v.preset_names().len().max(1);
            let mut t = Vec::with_capacity(frames);
            for f in 0..frames {
                if f % 120 == 0 {
                    v.select_preset((f / 120 * 5) % presets);
                }
                let off = (f * 4096) % (raw.len() - 4096);
                let tl = TimedLevel::from_raw(&raw[off..off + 4096], PlayState::Playing, f as i64 * 333_333);
                let s = Instant::now();
                v.render(&tl);
                std::hint::black_box(v.frame());
                t.push(s.elapsed().as_secs_f64() * 1e3);
            }
            let (fw, fh) = (v.frame().width(), v.frame().height());
            t.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mean = t.iter().sum::<f64>() / t.len() as f64;
            println!(
                "{:<10} {:<20} frame {:>4}x{:<4} mean {:7.2} ms  p50 {:7.2}  p99 {:7.2}  max {:7.2}",
                kind.id(),
                label,
                fw,
                fh,
                mean,
                t[t.len() / 2],
                t[t.len() * 99 / 100],
                t[t.len() - 1]
            );
        }
    }
}
