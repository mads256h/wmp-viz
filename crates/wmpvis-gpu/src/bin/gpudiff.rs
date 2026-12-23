//! Enhanced mode on the GPU against the CPU, every preset (see `check`):
//!
//!     gpudiff [--vis ID] [--preset P] [WxH] [--frames N] [--every K] [--hz N]
//!
//! `--hz` renders at that rate in smooth motion (each render 30/N of a frame), on
//! levels of each moment; `--frames` then counts renders.
//! The adapter is the default one (`WGPU_BACKEND`, `WGPU_ADAPTER_NAME` choose).

use wmpvis_core::synth;
use wmpvis_gpu::check;

fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1);
    let (mut size, mut frames, mut every) = ((640usize, 360usize), 300usize, 10usize);
    let (mut only, mut preset, mut hz) = (None, None, 30usize);
    while let Some(a) = args.next() {
        let mut num =
            |name: &str| args.next().and_then(|v| v.parse::<usize>().ok()).unwrap_or_else(|| panic!("{name} N"));
        match a.as_str() {
            "--vis" => only = Some(args.next().expect("--vis ID")),
            "--preset" => preset = Some(num("--preset")),
            "--frames" => frames = num("--frames"),
            "--every" => every = num("--every"),
            "--hz" => hz = num("--hz"),
            s if s.split('x').count() == 2 && s.split('x').all(|v| v.parse::<usize>().is_ok()) => {
                let v: Vec<usize> = s.split('x').map(|v| v.parse().unwrap()).collect();
                size = (v[0], v[1]);
            }
            s => panic!("unknown argument {s}"),
        }
    }
    let Some((device, queue, info)) = wmpvis_gpu::headless() else {
        eprintln!("no adapter");
        return std::process::ExitCode::FAILURE;
    };
    println!(
        "{} ({:?}), {}x{}, {frames} frames at {hz} Hz, compared every {every}",
        info.name, info.backend, size.0, size.1
    );
    let levels = synth::levels_at(frames, hz as u32);
    let step = 30.0 / hz as f64;
    let mut failed = 0;
    for kind in check::KINDS {
        if only.as_deref().is_some_and(|o| o != kind.id()) {
            continue;
        }
        let n = kind.create(7, 0).preset_names().len().max(1);
        for p in 0..n {
            if preset.is_some_and(|q| q != p) {
                continue;
            }
            let t = std::time::Instant::now();
            match check::compare_preset(&device, &queue, kind, p, size, &levels, every, step) {
                Ok(c) => {
                    println!("{} preset {p}: {c} frames identical ({:.1} s)", kind.id(), t.elapsed().as_secs_f64())
                }
                Err(e) => {
                    println!("{} preset {p}: {e}", kind.id());
                    failed += 1;
                }
            }
        }
    }
    if failed > 0 {
        println!("{failed} differ");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
