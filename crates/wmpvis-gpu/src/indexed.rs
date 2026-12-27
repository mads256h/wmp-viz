//! Enhanced mode on the GPU: runs the [`Script`]s a visualization records
//! (`wmpvis_core::record`) by replaying their plans (`wmpvis_core::plan`: the
//! buffers, maps and compute dispatches; its shaders repeat the CPU's integer
//! passes exactly), then colours the picture into a [`Presenter`]'s frame.
//! Nothing is read back.

use std::collections::HashMap;

use wgpu::util::DeviceExt;
use wmpvis_core::plan::{Bind, Cmd, Pipe, Plan, Planner, Res, Shown};
use wmpvis_core::record::Script;

use crate::Presenter;

/// Runs scripts; one per visualization.
pub struct Indexed {
    pipes: Vec<wgpu::ComputePipeline>,
    planner: Planner,
    plan: Plan,
    bufs: HashMap<Res, wgpu::Buffer>,
    trace: Option<wgpu::Queue>,
}

/// Whether the adapter can run [`Indexed`] (compute shaders, and storage buffers
/// as large as a 4K map).
pub fn supported(adapter: &wgpu::Adapter) -> bool {
    let caps = adapter.get_downlevel_capabilities();
    caps.flags.contains(wgpu::DownlevelFlags::COMPUTE_SHADERS)
        && adapter.limits().max_storage_buffers_per_shader_stage >= 4
        && adapter.limits().max_storage_buffer_binding_size >= 3840 * 2160 * 8
}

impl Indexed {
    pub fn new(device: &wgpu::Device) -> Self {
        let pipes = Pipe::ALL
            .iter()
            .map(|p| {
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(p.name()),
                    source: wgpu::ShaderSource::Wgsl(p.source().into()),
                });
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(p.name()),
                    layout: None,
                    module: &module,
                    entry_point: Some("main"),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
            .collect();
        let l = device.limits();
        let max_binding = l.max_storage_buffer_binding_size.min(l.max_buffer_size);
        Self { pipes, planner: Planner::new(max_binding), plan: Plan::default(), bufs: HashMap::new(), trace: None }
    }

    /// The size of the picture shown, once there is one.
    pub fn size(&self) -> Option<[u32; 2]> {
        self.planner.size()
    }

    /// Records `script`'s passes in `encoder`; an error if the device cannot hold
    /// its pictures.
    pub fn run(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        script: &Script,
    ) -> Result<(), String> {
        let _t = wmpvis_core::profile::span("gpu: record passes");
        let mut plan = std::mem::take(&mut self.plan);
        plan.clear();
        let r = self.planner.plan(script, &mut plan);
        self.replay(device, encoder, &plan, script);
        self.plan = plan;
        r
    }

    /// For finding a crash in a driver: each command printed, then submitted on
    /// `queue` and waited for (slow).
    pub fn set_trace(&mut self, queue: wgpu::Queue) {
        self.trace = Some(queue);
    }

    /// Colours the picture into `presenter`'s frame (as the last script presented
    /// it); false if there is nothing to show yet.
    pub fn colour(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        presenter: &mut Presenter,
    ) -> bool {
        let Some(s) = self.colour_into(device, encoder) else { return false };
        presenter.copy_frame(device, encoder, &self.bufs[&s.res], s.stride, s.size);
        true
    }

    fn colour_into(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) -> Option<Shown> {
        let mut plan = std::mem::take(&mut self.plan);
        plan.clear();
        let shown = self.planner.colour(&mut plan);
        self.replay(device, encoder, &plan, &Script::default());
        self.plan = plan;
        shown
    }

    fn replay(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, plan: &Plan, script: &Script) {
        let storage = |label, bytes: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: bytes, usage })
        };
        for cmd in &plan.cmds {
            if self.trace.is_some() {
                match cmd {
                    Cmd::Upload { id, map } => eprintln!("  upload map {id} ({} pairs)", map.len()),
                    Cmd::Dispatch { pipe, binds, groups } => eprintln!("  {} {groups:?} {binds:?}", pipe.name()),
                    other => eprintln!("  {other:?}"),
                }
            }
            match cmd {
                &Cmd::Alloc { res, bytes } => {
                    let usage =
                        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
                    let buf = device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("picture"),
                        size: bytes.max(16),
                        usage,
                        mapped_at_creation: false,
                    });
                    self.bufs.insert(res, buf);
                }
                Cmd::Upload { id, map } => {
                    let buf = storage("map", bytemuck::cast_slice(map.as_slice()), wgpu::BufferUsages::STORAGE);
                    self.bufs.insert(Res::Map(*id), buf);
                }
                Cmd::Forget { id } => {
                    self.bufs.remove(&Res::Map(*id));
                }
                Cmd::Clear { res, bytes } => encoder.clear_buffer(&self.bufs[res], 0, Some(*bytes)),
                Cmd::Dispatch { pipe, binds, groups } => {
                    let words = |r: &std::ops::Range<usize>| bytemuck::cast_slice(&plan.words[r.clone()]);
                    let owned: Vec<Option<wgpu::Buffer>> = binds
                        .iter()
                        .map(|b| match b {
                            Bind::Res(_) => None,
                            Bind::Words(r) => Some(storage("data", words(r), wgpu::BufferUsages::STORAGE)),
                            Bind::Uniform(r) => Some(storage("params", words(r), wgpu::BufferUsages::UNIFORM)),
                            Bind::Writes(r) => Some(storage(
                                "writes",
                                bytemuck::cast_slice(&script.writes[r.clone()]),
                                wgpu::BufferUsages::STORAGE,
                            )),
                            Bind::CWrites(r) => Some(storage(
                                "writes",
                                bytemuck::cast_slice(&script.cwrites[r.clone()]),
                                wgpu::BufferUsages::STORAGE,
                            )),
                        })
                        .collect();
                    let pipeline = &self.pipes[pipe.index()];
                    let entries: Vec<wgpu::BindGroupEntry> = binds
                        .iter()
                        .zip(&owned)
                        .enumerate()
                        .map(|(i, (b, o))| {
                            let buf = match (b, o) {
                                (Bind::Res(r), _) => &self.bufs[r],
                                (_, Some(o)) => o,
                                _ => unreachable!(),
                            };
                            wgpu::BindGroupEntry { binding: i as u32, resource: buf.as_entire_binding() }
                        })
                        .collect();
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: None,
                        layout: &pipeline.get_bind_group_layout(0),
                        entries: &entries,
                    });
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, &group, &[]);
                    pass.dispatch_workgroups(groups[0], groups[1], 1);
                }
            }
            // The command alone on the device (a crash is after its line).
            if let Some(queue) = &self.trace {
                let done = std::mem::replace(encoder, device.create_command_encoder(&Default::default()));
                queue.submit([done.finish()]);
                device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
            }
        }
    }

    /// Reads the 8-bit picture back (for checks): one byte a pixel.
    pub fn read_picture(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Vec<u8>> {
        let [w, h] = self.planner.size()?;
        let words: Vec<u32> = read(device, queue, self.bufs.get(&self.planner.picture8())?, (w * h) as u64 * 4);
        Some(words.into_iter().map(|v| v as u8).collect())
    }

    /// Reads colour picture `pic` back (for checks).
    pub fn read_colour(&self, device: &wgpu::Device, queue: &wgpu::Queue, pic: u8) -> Option<Vec<[u16; 4]>> {
        let buf = self.bufs.get(&Res::CPic(pic))?;
        let words: Vec<u32> = read(device, queue, buf, buf.size());
        Some(words.chunks(2).map(|v| [v[0] as u16, (v[0] >> 16) as u16, v[1] as u16, (v[1] >> 16) as u16]).collect())
    }

    /// Colours the picture and reads the frame back (for checks): `w`×`h`
    /// 0x00RRGGBB pixels.
    pub fn read_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Vec<u32>> {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("colour") });
        let Shown { res, stride, size: [w, h] } = self.colour_into(device, &mut encoder)?;
        queue.submit([encoder.finish()]);
        let rows: Vec<u32> = read(device, queue, &self.bufs[&res], stride as u64 * h as u64);
        let s = (stride / 4) as usize;
        Some(rows.chunks(s).flat_map(|r| r[..w as usize].iter().copied()).collect())
    }
}

/// `size` bytes of `buffer`, as words.
fn read(device: &wgpu::Device, queue: &wgpu::Queue, buffer: &wgpu::Buffer, size: u64) -> Vec<u32> {
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("readback") });
    encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, size);
    queue.submit([encoder.finish()]);
    let slice = staging.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
    let data = slice.get_mapped_range().expect("mapped");
    bytemuck::cast_slice(&data).to_vec()
}
