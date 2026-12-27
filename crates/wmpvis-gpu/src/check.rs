//! `gpudiff`: a visualization on the GPU against itself on the CPU. Two copies
//! from the same start are fed the same frames; one draws, the other records its
//! [`Script`](wmpvis_core::record::Script)s for [`Indexed`], and the frames must be
//! the same pixel for pixel. Hosts run [`selftest`] before using the GPU path, and
//! keep the CPU's if it fails.

use wmpvis_core::catalog::Kind;
use wmpvis_core::{TimedLevel, Visualization, synth};

use crate::Indexed;

/// Where the frames first differ.
#[derive(Debug)]
pub struct Mismatch {
    /// The render (from 0).
    pub frame: usize,
    /// How many pixels differ.
    pub pixels: usize,
    /// The first: x, y, the CPU's colour and the GPU's.
    pub first: (usize, usize, u32, u32),
}

impl std::fmt::Display for Mismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (x, y, c, g) = self.first;
        write!(
            f,
            "frame {}: {} pixels differ, the first at ({x}, {y}): CPU {c:06x}, GPU {g:06x}",
            self.frame, self.pixels
        )
    }
}

/// Whether `device` can run [`Indexed`] (see [`crate::limits`]).
pub fn usable(device: &wgpu::Device) -> bool {
    let l = device.limits();
    l.max_storage_buffers_per_shader_stage >= 4 && l.max_compute_workgroups_per_dimension >= 65535
}

/// Renders `cpu` and `gpu` (the same visualization, set up alike; `gpu` is put in
/// recording mode here) through `levels`, comparing the frames after every
/// `every`th render and the last. `Ok` is the number compared.
pub fn compare(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    cpu: &mut dyn Visualization,
    gpu: &mut dyn Visualization,
    levels: &[TimedLevel],
    every: usize,
) -> Result<usize, String> {
    if !gpu.set_recording(true) {
        return Err(format!("{} cannot record", gpu.title()));
    }
    let mut ix = Indexed::new(device);
    let mut compared = 0;
    // WMPVIS_GPU_TRACE: each frame's commands, then a wait for the device, so a
    // crash in the driver is after the last frame printed.
    let trace = std::env::var_os("WMPVIS_GPU_TRACE").is_some();
    for (f, tl) in levels.iter().enumerate() {
        cpu.render(tl);
        gpu.render(tl);
        let script = gpu.take_script().ok_or("not recording (enhanced mode off?)")?;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("check") });
        ix.run(device, &mut encoder, &script).map_err(|e| format!("frame {f}: {e}"))?;
        if trace {
            eprintln!("frame {f}:");
            for cmd in &ix.last_plan().cmds {
                match cmd {
                    wmpvis_core::plan::Cmd::Upload { id, map } => eprintln!("  upload map {id} ({} pairs)", map.len()),
                    wmpvis_core::plan::Cmd::Dispatch { pipe, binds, groups } => {
                        eprintln!("  {} {groups:?} {binds:?}", pipe.name())
                    }
                    other => eprintln!("  {other:?}"),
                }
            }
        }
        queue.submit([encoder.finish()]);
        if trace {
            device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
            eprintln!("  done");
        }
        if (f + 1) % every.max(1) != 0 && f + 1 != levels.len() {
            continue;
        }
        if trace {
            eprintln!("  colour and read back");
        }
        let Some(got) = ix.read_frame(device, queue) else { continue };
        let want = cpu.frame();
        let size = ix.size().expect("a frame");
        if [want.width() as u32, want.height() as u32] != size {
            return Err(format!("frame {f}: CPU {}x{}, GPU {}x{}", want.width(), want.height(), size[0], size[1]));
        }
        let w = want.width();
        let mut diff = want.pixels().iter().zip(&got).enumerate().filter(|(_, (a, b))| a != b);
        if let Some((i, (&c, &g))) = diff.next() {
            let pixels = 1 + diff.count();
            return Err(Mismatch { frame: f, pixels, first: (i % w, i / w, c, g) }.to_string());
        }
        compared += 1;
    }
    Ok(compared)
}

/// One visualization's preset, enhanced at `w`×`h`, through `frames` of the
/// synthetic signal (`synth`), compared every `every` frames; each render `step`
/// of a frame (smooth motion; 1: whole frames).
#[allow(clippy::too_many_arguments)]
pub fn compare_preset(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    kind: Kind,
    preset: usize,
    (w, h): (usize, usize),
    levels: &[TimedLevel],
    every: usize,
    step: f64,
) -> Result<usize, String> {
    let make = || {
        let mut v = kind.create(7, preset);
        v.set_enhanced(true);
        v.resize(w, h);
        v.select_preset(preset);
        v.set_step(step);
        v
    };
    let (mut cpu, mut gpu) = (make(), make());
    compare(device, queue, cpu.as_mut(), gpu.as_mut(), levels, every)
}

/// The visualizations whose enhanced mode runs on the GPU.
pub const KINDS: [Kind; 4] = [Kind::Battery, Kind::Ambience, Kind::Plenoptic, Kind::Alchemy];

/// A quick check of this device before a host uses the GPU path: a few presets
/// that use every pass, at a small size. `Err` says what differed.
pub fn selftest(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<(), String> {
    if !usable(device) {
        return Err("no compute shaders".into());
    }
    let levels = synth::levels(40);
    // Randomization (transitions), then presets with lines, dots, arcs and wave edges.
    for p in [0, 1, 7, 14] {
        compare_preset(device, queue, Kind::Battery, p, (200, 150), &levels, 8, 1.0)
            .map_err(|e| format!("Battery preset {p}: {e}"))?;
    }
    // Random (fills, every shape), Swirl, Niagara.
    for p in [0, 1, 9] {
        compare_preset(device, queue, Kind::Ambience, p, (200, 150), &levels, 8, 1.0)
            .map_err(|e| format!("Ambience preset {p}: {e}"))?;
    }
    // Smokey Circles (a blur into the layer, blended lines, the zoom), Vox (the
    // spectrum, a blur in place), Flame (sprites added).
    for p in [1, 3, 4] {
        compare_preset(device, queue, Kind::Plenoptic, p, (200, 150), &levels, 8, 1.0)
            .map_err(|e| format!("Plenoptic preset {p}: {e}"))?;
    }
    // Alchemy: the shift (a remap, the wrapped blur rounded down), strokes, balls.
    compare_preset(device, queue, Kind::Alchemy, 0, (200, 150), &levels, 8, 1.0)
        .map_err(|e| format!("Alchemy: {e}"))?;
    Ok(())
}
