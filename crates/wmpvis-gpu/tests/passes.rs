//! Enhanced mode on the GPU gives the CPU's frames (`check`), every visualization
//! that records (`check::KINDS`) and every preset, on
//! whatever adapter is there (skipped without one unless `WMPVIS_REQUIRE_GPU` is
//! set): playing, paused, then stopped (the fade, then the fill).

use wmpvis_core::{PlayState, TimedLevel, synth};
use wmpvis_gpu::check;

#[test]
fn every_preset_matches_the_cpu() {
    let Some((device, queue, info)) = wmpvis_gpu::headless().filter(|(d, _, _)| check::usable(d)) else {
        assert!(std::env::var_os("WMPVIS_REQUIRE_GPU").is_none(), "no adapter with compute shaders");
        eprintln!("skipped: no adapter with compute shaders");
        return;
    };
    eprintln!("{} ({:?})", info.name, info.backend);
    let mut levels = synth::levels(90);
    let with = |state| TimedLevel { state, ..TimedLevel::default() };
    levels.extend((0..5).map(|_| with(PlayState::Paused)));
    levels.extend((0..305).map(|_| with(PlayState::Stopped)));
    for kind in check::KINDS {
        let n = kind.create(7, 0).preset_names().len();
        for p in 0..n {
            // An odd size (the rows are not a multiple of the copy alignment).
            let r = check::compare_preset(&device, &queue, kind, p, (203, 117), &levels, 7);
            assert!(r.is_ok(), "{} preset {p}: {}", kind.id(), r.unwrap_err());
        }
    }
}

#[test]
fn selftest_passes() {
    let Some((device, queue, _)) = wmpvis_gpu::headless().filter(|(d, _, _)| check::usable(d)) else { return };
    let t = std::time::Instant::now();
    check::selftest(&device, &queue).unwrap();
    eprintln!("self-test: {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
}
