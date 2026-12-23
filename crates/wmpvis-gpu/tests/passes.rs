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

/// The colour blur alone, where the presets do not take it: very wide (stages
/// dividing early), wrapped round (more than once, on a tiny picture), rounded down
/// to levels.
#[test]
fn colour_blurs_match_the_cpu() {
    use wmpvis_core::record::{Finish, Pass, Script, apply16, cwrite, op};
    let Some((device, queue, _)) = wmpvis_gpu::headless().filter(|(d, _, _)| check::usable(d)) else {
        assert!(std::env::var_os("WMPVIS_REQUIRE_GPU").is_none(), "no adapter with compute shaders");
        return;
    };
    let mut state = 11u32;
    let mut rand = move || {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
        state >> 8
    };
    let cases = [
        ((61, 47), (2.0, 5.0), false, Finish::Loss(300)),
        ((61, 47), (900.0, 1200.0), false, Finish::Loss(0)),
        ((300, 40), (2500.0, 40.0), false, Finish::Loss(1)),
        ((61, 47), (40.0, 7.0), true, Finish::Floor),
        ((7, 5), (60.0, 30.0), true, Finish::Floor),
        ((7, 5), (60.0, 30.0), false, Finish::Loss(5)),
    ];
    for ((w, h), var, wrap, finish) in cases {
        let n = w * h;
        let writes: Vec<_> = (0..n as u32)
            .map(|i| cwrite(i, op::BLEND, 65536, [rand() % 65281, rand() % 65281, rand() % 65281, 0]))
            .collect();
        let mut pic = vec![[0u16; 4]; n];
        for (p, &v) in pic.iter_mut().zip(&writes) {
            apply16(p, v);
        }
        let (want, pass) = wmpvis_core::record::blur_now(&pic, w, h, var, wrap, finish);
        let script = Script {
            passes: vec![
                Pass::CReset { w: w as u32, h: h as u32, n: 2 },
                Pass::CWrites { pic: 0, writes: 0..n, runs: 0..n },
                pass,
            ],
            cwrites: writes,
            runs: (0..n as u32).collect(),
            ..Default::default()
        };
        let mut ix = wmpvis_gpu::Indexed::new(&device);
        let mut encoder = device.create_command_encoder(&Default::default());
        ix.run(&device, &mut encoder, &script).unwrap();
        queue.submit([encoder.finish()]);
        let got = ix.read_colour(&device, &queue, 1).unwrap();
        let bad = want.iter().zip(&got).position(|(a, b)| a != b);
        assert!(
            bad.is_none(),
            "{w}x{h} {var:?} wrap {wrap} {finish:?}: pixel {bad:?}: {:?} vs {:?}",
            want[bad.unwrap()],
            got[bad.unwrap()]
        );
        assert!(want.iter().any(|p| p[0] != 0), "something left");
    }
}
