//! Enhanced mode on the GPU gives the CPU's frames (`check`), every visualization
//! that records (`check::KINDS`) and every preset, on
//! whatever adapter is there (skipped without one unless `WMPVIS_REQUIRE_GPU` is
//! set): playing, paused, then stopped (the fade, then the fill).

use wmpvis_core::{PlayState, TimedLevel, synth};
use wmpvis_gpu::check;

type Gpu = (wgpu::Device, wgpu::Queue, wgpu::AdapterInfo);

/// The adapter's device, if it has compute shaders: one for every test, used by one
/// test at a time (the guard). Devices made on several threads at once crash Windows'
/// software adapter (WARP) with an access violation.
fn gpu()
-> Option<(std::sync::MutexGuard<'static, ()>, &'static wgpu::Device, &'static wgpu::Queue, &'static wgpu::AdapterInfo)>
{
    static GPU: std::sync::OnceLock<Option<Gpu>> = std::sync::OnceLock::new();
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // A test that failed holding the guard leaves the device as usable as before.
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let (device, queue, info) =
        GPU.get_or_init(|| wmpvis_gpu::headless().filter(|(d, _, _)| check::usable(d))).as_ref()?;
    Some((turn, device, queue, info))
}

#[test]
fn every_preset_matches_the_cpu() {
    let Some((_turn, device, queue, info)) = gpu() else {
        assert!(std::env::var_os("WMPVIS_REQUIRE_GPU").is_none_or(|v| v.is_empty()), "no adapter with compute shaders");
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
            // Where a crash in the driver happened, with --nocapture (CI on Windows).
            eprintln!("{} preset {p}", kind.id());
            // An odd size (the rows are not a multiple of the copy alignment).
            let r = check::compare_preset(device, queue, kind, p, (203, 117), &levels, 7, 1.0);
            assert!(r.is_ok(), "{} preset {p}: {}", kind.id(), r.unwrap_err());
        }
    }
}

#[test]
fn selftest_passes() {
    let Some((_turn, device, queue, _)) = gpu() else { return };
    let t = std::time::Instant::now();
    check::selftest(device, queue).unwrap();
    eprintln!("self-test: {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
}

/// The colour blur alone, where the presets do not take it: very wide (stages
/// dividing early), wrapped round (more than once, on a tiny picture), rounded down
/// to levels.
#[test]
fn colour_blurs_match_the_cpu() {
    use wmpvis_core::record::{Finish, Pass, Script, apply16, cwrite, op};
    let Some((_turn, device, queue, _)) = gpu() else {
        assert!(std::env::var_os("WMPVIS_REQUIRE_GPU").is_none_or(|v| v.is_empty()), "no adapter with compute shaders");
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
        let mut ix = wmpvis_gpu::Indexed::new(device);
        let mut encoder = device.create_command_encoder(&Default::default());
        ix.run(device, &mut encoder, &script).unwrap();
        queue.submit([encoder.finish()]);
        let got = ix.read_colour(device, queue, 1).unwrap();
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

/// The colour remap on raw pictures (its rounding hides in frames: Alchemy's blur
/// rounds down to levels after it): positions off the picture, between pixels,
/// and the top rows; and flowing part of the way (smooth motion).
#[test]
fn colour_remap_matches_the_cpu() {
    use std::sync::Arc;
    use wmpvis_core::record::{Pass, Script, apply16, cwrite, op};
    let Some((_turn, device, queue, _)) = gpu() else {
        assert!(std::env::var_os("WMPVIS_REQUIRE_GPU").is_none_or(|v| v.is_empty()), "no adapter with compute shaders");
        return;
    };
    let mut state = 5u32;
    let mut rand = move || {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
        state >> 8
    };
    // Part 0 remaps wholly; else smooth motion's flow part of the way (wrapping,
    // jumps past three pixels whole).
    for (((w, h), top_rows), part) in
        [((61, 47), 3u32), ((300, 40), 0), ((7, 5), 5)].into_iter().flat_map(|c| [(c, 0), (c, 77), (c, 255)])
    {
        let n = w * h;
        let writes: Vec<_> = (0..n as u32)
            .map(|i| cwrite(i, op::BLEND, 65536, [rand() % 65281, rand() % 65281, rand() % 65281, 0]))
            .collect();
        let mut pic = vec![[0u16; 4]; n];
        for (p, &v) in pic.iter_mut().zip(&writes) {
            apply16(p, v);
        }
        // Positions up to two pixels off each side, in 1/256.
        let mut pos = |n: usize| (rand() % ((n as u32 + 4) * 256)) as i32 - 512;
        let map: Vec<[i32; 2]> = (0..n).map(|_| [pos(w), pos(h)]).collect();
        let top = [[pos(w), pos(h)], [pos(w), pos(h)]];
        let remap = Pass::CRemap { src: 0, dst: 1, map: Arc::new(map), top, top_rows, part, jump: 3 * 256 };
        let want = wmpvis_core::record::remap_now(&pic, w, h, &remap);
        let script = Script {
            passes: vec![
                Pass::CReset { w: w as u32, h: h as u32, n: 2 },
                Pass::CWrites { pic: 0, writes: 0..n, runs: 0..n },
                remap,
            ],
            cwrites: writes,
            runs: (0..n as u32).collect(),
            ..Default::default()
        };
        let mut ix = wmpvis_gpu::Indexed::new(device);
        let mut encoder = device.create_command_encoder(&Default::default());
        ix.run(device, &mut encoder, &script).unwrap();
        queue.submit([encoder.finish()]);
        let got = ix.read_colour(device, queue, 1).unwrap();
        let bad = want.iter().zip(&got).position(|(a, b)| a != b);
        assert!(bad.is_none(), "{w}x{h}: pixel {bad:?}: {:?} vs {:?}", want[bad.unwrap()], got[bad.unwrap()]);
    }
}

/// Colour writes on raw pictures, every op with any weight it may take (a blend
/// past either end: Alchemy's balls at a level above 1, which the synthetic signal
/// does not reach), several to a pixel.
#[test]
fn colour_writes_match_the_cpu() {
    use wmpvis_core::record::{Pass, Script, apply16, cwrite, op};
    let Some((_turn, device, queue, _)) = gpu() else {
        assert!(std::env::var_os("WMPVIS_REQUIRE_GPU").is_none_or(|v| v.is_empty()), "no adapter with compute shaders");
        return;
    };
    let mut state = 9u32;
    let mut rand = move || {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
        state >> 8
    };
    let (w, h) = (97usize, 61usize);
    let n = w * h;
    // Each pixel set, then up to 5 more writes of any op.
    let mut writes = Vec::new();
    for i in 0..n as u32 {
        writes.push(cwrite(i, op::BLEND, 65536, [rand() % 65281, rand() % 65281, rand() % 65281, rand() % 65281]));
        for _ in 0..rand() % 6 {
            let v = [rand() % 65281, rand() % 65281, rand() % 65281, rand() % 65281];
            writes.push(match rand() % 3 {
                0 => cwrite(i, op::ADD, 0, v.map(|c| c / 3)),
                1 => cwrite(i, op::BLEND, (rand() % 210_000) as i32 as u32 - 70_000, v),
                _ => cwrite(i, op::SCALE, rand() % 257, [0; 4]),
            });
        }
    }
    let mut want = vec![[0u16; 4]; n];
    for &v in &writes {
        apply16(&mut want[v[0] as usize], v);
    }
    let mut runs = vec![0u32];
    runs.extend((1..writes.len()).filter(|&k| writes[k][0] != writes[k - 1][0]).map(|k| k as u32));
    let script = Script {
        passes: vec![
            Pass::CReset { w: w as u32, h: h as u32, n: 1 },
            Pass::CWrites { pic: 0, writes: 0..writes.len(), runs: 0..runs.len() },
        ],
        cwrites: writes,
        runs,
        ..Default::default()
    };
    let mut ix = wmpvis_gpu::Indexed::new(device);
    let mut encoder = device.create_command_encoder(&Default::default());
    ix.run(device, &mut encoder, &script).unwrap();
    queue.submit([encoder.finish()]);
    let got = ix.read_colour(device, queue, 0).unwrap();
    let bad = want.iter().zip(&got).position(|(a, b)| a != b);
    assert!(bad.is_none(), "pixel {bad:?}: {:?} vs {:?}", want[bad.unwrap()], got[bad.unwrap()]);
}
