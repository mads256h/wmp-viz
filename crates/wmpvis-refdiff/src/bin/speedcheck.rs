//! Checks smooth motion (`Visualization::set_step`): that a visualization rendered
//! faster than 30 frames a second, a step of a frame at a time, moves at the
//! original's speed and keeps its look.
//!
//! ```text
//! speedcheck [--hz N] [--seconds S] [--vis ID] [--preset N] [--each] [--dump DIR] [WxH]
//! ```
//!
//! `--each` also prints every moment's motion and brightness, both runs; `--dump
//! DIR` saves the smooth run's frames round each moment (`ID-pP-tT-{0,mid,1}.ppm`:
//! the frame before, the render halfway, the moment).
//!
//! Each preset runs twice in enhanced mode on `wmpvis_core::synth`'s music: at 30
//! frames a second, and at `--hz` (150 by default: five renders a frame) with the
//! step 30/hz and the levels of each moment. At the same moments (every third of a
//! second after the first two seconds) it compares
//! - **motion**: how much the picture changes in a 30th of a second (mean absolute
//!   difference per channel between the frames then and a 30th earlier). Moving
//!   faster changes more.
//! - **brightness**: the mean level. Trails and fades that decay per frame decay
//!   faster when stepped more often, and the picture darkens.
//!
//! and prints both runs' means and their ratios (smooth / 30 fps), flagged when off
//! by more than 25%; **between**: how far the smooth run's render halfway through
//! the frame before each moment is from that frame's start, over how far the
//! moment is from it (renders between frames should lie between them; dots that
//! move further than their size, and palette indices, push it to 1 and past, so
//! it is only shown); and how far apart the two runs' frames are at the same moments
//! (for visualizations without random effects: near 0). Random effects make two runs differ in detail, so the means
//! are over the whole run; longer runs compare better.
use wmpvis_core::catalog::Kind;
use wmpvis_core::{Surface, synth};

struct Stats {
    motion: f64,
    brightness: f64,
    /// Each moment's motion and brightness.
    each: Vec<(f64, f64)>,
    /// The mean "between" (smooth runs).
    between: f64,
    /// The frames at the moments compared.
    frames: Vec<Vec<u32>>,
}

fn mean_level(s: &Surface) -> f64 {
    let px = s.pixels();
    let sum: u64 = px.iter().map(|&p| ((p >> 16 & 0xff) + (p >> 8 & 0xff) + (p & 0xff)) as u64).sum();
    sum as f64 / (px.len() as f64 * 3.0)
}

fn diff(a: &[u32], b: &[u32]) -> f64 {
    let ch = |p: u32, sh: u32| (p >> sh & 0xff) as i32;
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(&p, &q)| [0, 8, 16].iter().map(|&sh| (ch(p, sh) - ch(q, sh)).unsigned_abs() as u64).sum::<u64>())
        .sum();
    sum as f64 / (a.len() as f64 * 3.0)
}

/// One run: `k` renders a frame (step 1/k), `seconds` long.
fn save(path: &str, s: &[u32], (w, h): (usize, usize)) {
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    out.extend(s.iter().flat_map(|&p| [(p >> 16) as u8, (p >> 8) as u8, p as u8]));
    std::fs::write(path, out).expect("writing a frame");
}

fn run(kind: Kind, preset: usize, (w, h): (usize, usize), k: usize, seconds: usize, dump: Option<&str>) -> Stats {
    let mut vis = kind.create(7, preset);
    vis.resize(w, h);
    vis.set_enhanced(true);
    vis.set_step(1.0 / k as f64);
    let n = (seconds + 1) * 30 * k;
    let levels = synth::levels_at(n, (30 * k) as u32);
    let (mut motion, mut brightness, mut count) = (0.0, 0.0, 0);
    let mut frames = Vec::new();
    let mut each = Vec::new();
    let mut before: Option<Vec<u32>> = None;
    let mut mid: Option<Vec<u32>> = None;
    let (mut between, mut nb) = (0.0, 0);
    // From a second in: both runs start on a whole frame (before the analysis's
    // first window, the levels are silence for a different number of renders).
    for (i, l) in levels.iter().enumerate().skip(30 * k) {
        vis.render(l);
        // A 30th of a second before each moment, keep the frame.
        let frame = i + 1;
        if frame % (10 * k) == (10 * k) - k {
            before = Some(vis.frame().pixels().to_vec());
        }
        if k > 1 && frame % (10 * k) == (10 * k) - k / 2 {
            mid = Some(vis.frame().pixels().to_vec());
        }
        if frame % (10 * k) == 0 && frame >= 90 * k {
            let f = vis.frame();
            if let Some(b) = &before
                && b.len() == f.pixels().len()
            {
                let (m, l) = (diff(b, f.pixels()), mean_level(f));
                if let (Some(dir), Some(mid)) = (dump, &mid) {
                    let size = (f.width(), f.height());
                    let at = format!("{dir}/{}-p{preset}-t{}", kind.id(), frame / k);
                    save(&format!("{at}-0.ppm"), b, size);
                    save(&format!("{at}-mid.ppm"), mid, size);
                    save(&format!("{at}-1.ppm"), f.pixels(), size);
                }
                if let Some(mid) = mid.as_ref().filter(|v| v.len() == b.len())
                    && m > 0.05
                {
                    between += diff(b, mid) / m;
                    nb += 1;
                }
                each.push((m, l));
                motion += m;
                brightness += l;
                count += 1;
                frames.push(f.pixels().to_vec());
            }
        }
    }
    let c = count.max(1) as f64;
    Stats { motion: motion / c, brightness: brightness / c, each, between: between / nb.max(1) as f64, frames }
}

fn main() {
    let mut hz = 150usize;
    let mut seconds = 20usize;
    let mut only = None;
    let mut preset: Option<usize> = None;
    let mut size = (480, 360);
    let mut show_each = false;
    let mut dump: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--hz" => hz = args.next().and_then(|v| v.parse().ok()).expect("--hz N"),
            "--seconds" => seconds = args.next().and_then(|v| v.parse().ok()).expect("--seconds S"),
            "--vis" => only = args.next(),
            "--each" => show_each = true,
            "--dump" => dump = Some(args.next().expect("--dump DIR")),
            "--preset" => preset = Some(args.next().and_then(|v| v.parse().ok()).expect("--preset N")),
            "-h" | "--help" => {
                println!("speedcheck [--hz N] [--seconds S] [--vis ID] [--preset N] [--each] [--dump DIR] [WxH]");
                return;
            }
            s => {
                let (w, h) = s.split_once('x').expect("WxH");
                size = (w.parse().expect("width"), h.parse().expect("height"));
            }
        }
    }
    assert!(hz.is_multiple_of(30) && hz >= 30, "--hz: a multiple of 30");
    let k = hz / 30;
    println!(
        "{:<10} {:>6}  {:>17} {:>6}  {:>17} {:>6}  {:>7}  {:>6}",
        "", "preset", "motion 30 / smooth", "ratio", "bright 30 / smooth", "ratio", "between", "apart"
    );
    let mut flagged = 0;
    for kind in Kind::ALL {
        if kind == Kind::Scope || only.as_deref().is_some_and(|o| o != kind.id()) {
            continue;
        }
        let mut probe = kind.create(7, 0);
        if !probe.set_enhanced(true) {
            continue;
        }
        let presets = probe.preset_names().len().max(1);
        for p in 0..presets {
            if preset.is_some_and(|q| q != p) {
                continue;
            }
            let a = run(kind, p, size, 1, seconds, None);
            let b = run(kind, p, size, k, seconds, dump.as_deref());
            let ratio = |x: f64, y: f64| if x > 0.0 { y / x } else { f64::NAN };
            let (rm, rb) = (ratio(a.motion, b.motion), ratio(a.brightness, b.brightness));
            let off = |r: f64| !(0.8..=1.25).contains(&r);
            // The runs' frames at the same moments, apart (deterministic
            // visualizations: near 0).
            let apart =
                a.frames.iter().zip(&b.frames).map(|(x, y)| diff(x, y)).sum::<f64>() / a.frames.len().max(1) as f64;
            if show_each {
                for (i, (x, y)) in a.each.iter().zip(&b.each).enumerate() {
                    let t = 3.0 + i as f64 / 3.0;
                    println!("    {t:6.2}s  motion {:7.2} {:7.2}  bright {:7.2} {:7.2}", x.0, y.0, x.1, y.1);
                }
            }
            let flag = if off(rm) || off(rb) { "  <-- off" } else { "" };
            flagged += !flag.is_empty() as usize;
            println!(
                "{:<10} {p:>6}  {:>8.2} {:>8.2} {rm:>6.2}  {:>8.2} {:>8.2} {rb:>6.2}  {:>7.2}  {apart:>6.2}{flag}",
                kind.id(),
                a.motion,
                b.motion,
                a.brightness,
                b.brightness,
                b.between
            );
        }
    }
    println!("{flagged} off by more than 25%");
}
