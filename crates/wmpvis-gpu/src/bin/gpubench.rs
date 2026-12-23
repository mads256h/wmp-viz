//! Times enhanced mode with its passes on the GPU, as `visbench` times the CPU's:
//! presets cycled every 120 frames (5 apart), the synthetic signal, 600 frames.
//!
//!     gpubench [--vis ID] [--preset P] [--frames N] [WxH ...]
//!
//! Per frame: the CPU's part (render, recording the passes, submitting them) and
//! the whole, until the GPU has coloured the frame (each frame waited for, so the
//! two do not overlap as they do in the app: the whole is an upper bound).

use std::time::Instant;
use wmpvis_core::synth;
use wmpvis_gpu::{Indexed, Presenter, check};

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut frames, mut only, mut sizes, mut passes) = (600usize, None, Vec::new(), false);
    let mut preset: Option<usize> = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--frames" => frames = args.next().and_then(|v| v.parse().ok()).expect("--frames N"),
            "--vis" => only = args.next(),
            "--passes" => passes = true,
            "--preset" => preset = args.next().and_then(|v| v.parse().ok()),
            s => {
                let (w, h) = s.split_once('x').expect("WxH");
                sizes.push((w.parse::<usize>().expect("width"), h.parse::<usize>().expect("height")));
            }
        }
    }
    if sizes.is_empty() {
        sizes.push((2560, 1440));
    }
    let (device, queue, info) = wmpvis_gpu::headless().expect("an adapter");
    assert!(check::usable(&device), "no compute shaders");
    println!("{} ({:?})", info.name, info.backend);
    if passes {
        return each_pass(&device, &queue, &sizes);
    }
    let levels = synth::levels(frames);
    let mut presenter = Presenter::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    for kind in check::KINDS {
        if only.as_deref().is_some_and(|o| o != kind.id()) {
            continue;
        }
        for &(w, h) in &sizes {
            let mut v = kind.create(7, 0);
            v.set_enhanced(true);
            v.resize(w, h);
            v.set_recording(true);
            let presets = v.preset_names().len().max(1);
            let mut ix = Indexed::new(&device);
            let (mut cpu, mut all) = (Vec::new(), Vec::new());
            let mut writes = Vec::new();
            wmpvis_core::profile::take();
            for (f, tl) in levels.iter().enumerate() {
                if f % 120 == 0 {
                    v.select_preset(preset.unwrap_or(f / 120 * 5 % presets));
                }
                let t = Instant::now();
                v.render(tl);
                let script = v.take_script().expect("recording");
                writes.push((script.writes.len() + script.cwrites.len(), preset.unwrap_or(f / 120 * 5 % presets)));
                let mut encoder = device.create_command_encoder(&Default::default());
                ix.run(&device, &mut encoder, &script).expect("runs");
                ix.colour(&device, &mut encoder, &mut presenter);
                queue.submit([encoder.finish()]);
                cpu.push(t.elapsed().as_secs_f64() * 1e3);
                device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
                all.push(t.elapsed().as_secs_f64() * 1e3);
            }
            let stats = |v: &mut Vec<f64>| {
                v.sort_by(f64::total_cmp);
                let mean = v.iter().sum::<f64>() / v.len() as f64;
                format!(
                    "mean {mean:6.2}  p50 {:6.2}  p99 {:6.2}  max {:6.2}",
                    v[v.len() / 2],
                    v[v.len() * 99 / 100],
                    v[v.len() - 1]
                )
            };
            // Each preset's mean CPU part and writes.
            let mut per: std::collections::BTreeMap<usize, (f64, usize, usize)> = Default::default();
            for (&ms, &(n, p)) in cpu.iter().zip(&writes) {
                let e = per.entry(p).or_default();
                *e = (e.0 + ms, e.1 + n, e.2 + 1);
            }
            for (p, (ms, n, c)) in per {
                println!("{:10} preset {p}: cpu {:6.2} ms, {} writes a frame", "", ms / c as f64, n / c);
            }
            println!("{:10} {w}x{h}  cpu {}", kind.id(), stats(&mut cpu));
            println!("{:10} {w}x{h}  all {}", "", stats(&mut all));
            let total: usize = writes.iter().map(|w| w.0).sum();
            writes.sort();
            let (p50, p99, max) =
                (writes[writes.len() / 2].0, writes[writes.len() * 99 / 100].0, writes[writes.len() - 1]);
            println!(
                "{:10} pixel writes a frame: mean {}, p50 {p50}, p99 {p99}, max {} (preset {})",
                "",
                total / frames,
                max.0,
                max.1
            );
            for (name, ms, calls) in wmpvis_core::profile::take() {
                println!("    {name:26} {:6.2} ms/frame ({calls} calls)", ms / frames as f64);
            }
        }
    }
}

/// `--passes`: each kind of pass alone, 50 times, at each size (Battery's blur
/// kernels for the size).
fn each_pass(device: &wgpu::Device, queue: &wgpu::Queue, sizes: &[(usize, usize)]) {
    use std::sync::Arc;
    use wmpvis_core::record::{Pass, Script};
    for &(w, h) in sizes {
        let (w, h) = (w as u32, h as u32);
        let k = (w as f64 / 384.0).min(h as f64 / 288.0);
        let kernel = |k: f64| {
            // The blur's variance is 0.4·k² (wmp::hires::Blur): radius about 3σ.
            let r = (3.0 * (0.4 * k * k).sqrt()).ceil() as usize;
            let mut v = vec![4096 / (2 * r as u32 + 1); 2 * r + 1];
            v[r] += 4096 - v.iter().sum::<u32>();
            Arc::new(v)
        };
        let map = Arc::new(
            (0..w * h).map(|i| [((i % w) * 256 + 77) as i32, ((i / w) * 256 + 13) as i32]).collect::<Vec<_>>(),
        );
        // Sorted, one a pixel.
        let writes: Vec<[u32; 2]> = (0..200_000u32).map(|i| [i * 17 % (w * h), 3 | 30000 << 8]).collect();
        let cases: Vec<(&str, Script)> = vec![
            (
                "blur",
                Script {
                    passes: vec![Pass::Blur { kh: kernel(k), kv: kernel(k), ring: Box::new([1; 256]), wrap: true }],
                    ..Default::default()
                },
            ),
            (
                "blur across only",
                Script {
                    passes: vec![Pass::Blur {
                        kh: kernel(k),
                        kv: Arc::new(vec![4096]),
                        ring: Box::new([1; 256]),
                        wrap: true,
                    }],
                    ..Default::default()
                },
            ),
            (
                "blur down only",
                Script {
                    passes: vec![Pass::Blur {
                        kh: Arc::new(vec![4096]),
                        kv: kernel(k),
                        ring: Box::new([1; 256]),
                        wrap: true,
                    }],
                    ..Default::default()
                },
            ),
            (
                "blur, radius 0",
                Script {
                    passes: vec![Pass::Blur {
                        kh: Arc::new(vec![4096]),
                        kv: Arc::new(vec![4096]),
                        ring: Box::new([1; 256]),
                        wrap: true,
                    }],
                    ..Default::default()
                },
            ),
            (
                "remap",
                Script { passes: vec![Pass::Remap { map: map.clone(), old: None, view: None }], ..Default::default() },
            ),
            (
                "remap, transition",
                Script {
                    passes: vec![Pass::Remap { map: map.clone(), old: Some((map.clone(), 30000)), view: None }],
                    ..Default::default()
                },
            ),
            (
                "200k writes",
                Script {
                    passes: vec![Pass::Writes { writes: 0..writes.len(), runs: 0..writes.len() }],
                    writes: writes.clone(),
                    runs: (0..writes.len() as u32).collect(),
                    ..Default::default()
                },
            ),
        ];
        println!("{w}x{h} (blur radius {})", kernel(k).len() / 2);
        for (name, script) in cases {
            let mut ix = Indexed::new(device);
            let reset = Script { passes: vec![Pass::Reset { w, h }], ..Default::default() };
            let mut e = device.create_command_encoder(&Default::default());
            ix.run(device, &mut e, &reset).expect("runs");
            ix.run(device, &mut e, &script).expect("runs");
            queue.submit([e.finish()]);
            device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
            let t = Instant::now();
            for _ in 0..50 {
                let mut e = device.create_command_encoder(&Default::default());
                ix.run(device, &mut e, &script).expect("runs");
                queue.submit([e.finish()]);
            }
            device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
            println!("  {name:18} {:7.2} ms", t.elapsed().as_secs_f64() * 1e3 / 50.0);
        }
    }
}
