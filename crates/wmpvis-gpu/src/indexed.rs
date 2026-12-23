//! Enhanced mode on the GPU: runs the [`Script`]s a visualization records
//! (`wmpvis_core::record`) with compute shaders that repeat the CPU's integer
//! passes exactly, then colours the picture into a [`Presenter`]'s frame. Nothing
//! is read back. 8-bit pictures (Battery's, Ambience's) here (`indexed/*.wgsl`),
//! colour ones (Plenoptic's) in [`rgb`].

mod rgb;

use std::collections::HashMap;

use wgpu::util::DeviceExt;
use wmpvis_core::record::{Map, Pass, Present, Script};

use crate::Presenter;

const COMMON: &str = include_str!("indexed/common.wgsl");

/// The pictures of one size.
struct Pics {
    w: u32,
    h: u32,
    /// The picture and the scratch one (swapped by the full-frame passes).
    pic: [wgpu::Buffer; 2],
    cur: usize,
    /// The blur's intermediate sums.
    tmp: wgpu::Buffer,
    /// The coloured frame, rows padded to the copy alignment.
    out: wgpu::Buffer,
    stride: u32,
}

/// Runs scripts; one per visualization.
pub struct Indexed {
    remap: wgpu::ComputePipeline,
    across: wgpu::ComputePipeline,
    down: wgpu::ComputePipeline,
    writes: wgpu::ComputePipeline,
    lut: wgpu::ComputePipeline,
    colour: wgpu::ComputePipeline,
    pics: Option<Pics>,
    /// Maps on the GPU, by the address of the visualization's: holding the map
    /// keeps the address from being reused. Dropped once the visualization has.
    maps: HashMap<usize, (Map, wgpu::Buffer)>,
    present: Option<Present>,
    /// Where each pixel's writes start (rebased, and where the last ends).
    runs: Vec<u32>,
    rgb: rgb::Pipelines,
    cpics: Option<rgb::Pics>,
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
        let pipeline = &|name: &str, src: &str| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(name),
                source: wgpu::ShaderSource::Wgsl(format!("{COMMON}\n{src}").into()),
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(name),
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Self {
            remap: pipeline("remap", include_str!("indexed/remap.wgsl")),
            across: pipeline("blur across", include_str!("indexed/across.wgsl")),
            down: pipeline("blur down", include_str!("indexed/down.wgsl")),
            writes: pipeline("writes", include_str!("indexed/writes.wgsl")),
            lut: pipeline("lut", include_str!("indexed/lut.wgsl")),
            colour: pipeline("colour", include_str!("indexed/colour.wgsl")),
            pics: None,
            maps: HashMap::new(),
            present: None,
            runs: Vec::new(),
            rgb: rgb::Pipelines::new(pipeline),
            cpics: None,
        }
    }

    /// The size of the picture shown, once there is one.
    pub fn size(&self) -> Option<[u32; 2]> {
        match self.present.as_ref()? {
            Present::Indexed { .. } => self.pics.as_ref().map(|p| [p.w, p.h]),
            Present::Colour { .. } => self.cpics.as_ref().map(|p| [p.w, p.h]),
        }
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
        for pass in &script.passes {
            match pass {
                Pass::Reset { w, h } => self.reset(device, *w, *h),
                Pass::CReset { w, h, n } => {
                    if !rgb::fits(device, *w, *h) {
                        self.cpics = None;
                        return Err(format!("{w}x{h} colour pictures do not fit this device's buffers"));
                    }
                    self.cpics = Some(rgb::Pics::new(device, *w, *h, *n));
                }
                Pass::CBlur { .. } | Pass::CSample { .. } | Pass::CSprites { .. } | Pass::CBars { .. } => {
                    if let Some(c) = &self.cpics {
                        c.run(device, encoder, &self.rgb, pass);
                    }
                }
                Pass::CRemap { src, dst, map, top, top_rows } => {
                    let Some([w, h]) = self.cpics.as_ref().map(|c| [c.w, c.h]) else { continue };
                    let buf = self.map(device, map, (w * h) as usize);
                    let c = self.cpics.as_ref().expect("checked");
                    c.remap(device, encoder, &self.rgb, (*src, *dst), &buf, *top, *top_rows);
                }
                Pass::CWrites { pic, writes, runs } => {
                    let Some(c) = &self.cpics else { continue };
                    if writes.is_empty() {
                        continue;
                    }
                    let _t = wmpvis_core::profile::span("gpu: writes");
                    self.runs.clear();
                    self.runs.extend(script.runs[runs.clone()].iter().map(|&r| r - writes.start as u32));
                    self.runs.push(writes.len() as u32);
                    c.writes(device, encoder, &self.rgb, *pic, &script.cwrites[writes.clone()], &self.runs);
                }
                Pass::Writes { writes, runs } => self.writes(
                    device,
                    encoder,
                    &script.writes[writes.clone()],
                    &script.runs[runs.clone()],
                    writes.start,
                ),
                Pass::Remap { map, old } => {
                    let Some(p) = &self.pics else { continue };
                    let (w, h) = (p.w, p.h);
                    let map_buf = self.map(device, map, (w * h) as usize);
                    let old_buf = old.as_ref().map(|(m, _)| self.map(device, m, (w * h) as usize));
                    let t = old.as_ref().map_or(0, |(_, t)| *t);
                    let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("remap"),
                        contents: bytemuck::cast_slice(&[w, h, t, old.is_some() as u32]),
                        usage: wgpu::BufferUsages::UNIFORM,
                    });
                    let p = self.pics.as_mut().expect("checked");
                    let (src, dst) = (&p.pic[p.cur], &p.pic[1 - p.cur]);
                    let old_buf = old_buf.as_ref().unwrap_or(&map_buf);
                    let group = bind(device, &self.remap, &[&params, src, dst, &map_buf, old_buf]);
                    dispatch(encoder, &self.remap, &group, w * h);
                    p.cur = 1 - p.cur;
                }
                Pass::Blur { kh, kv, ring, wrap } => {
                    let Some(p) = &mut self.pics else { continue };
                    let head = |k: &[u32]| [p.w, p.h, *wrap as u32, (k.len() / 2) as u32];
                    let across: Vec<u32> = head(kh).into_iter().chain(kh.iter().copied()).collect();
                    let down: Vec<u32> =
                        head(kv).into_iter().chain(kv.iter().copied()).chain(ring.iter().map(|&v| v as u32)).collect();
                    let (a, d) = (storage(device, "blur across", &across), storage(device, "blur down", &down));
                    let (src, dst) = (&p.pic[p.cur], &p.pic[1 - p.cur]);
                    let group = bind(device, &self.across, &[&a, src, &p.tmp]);
                    dispatch_2d(encoder, &self.across, &group, [p.w.div_ceil(256), p.h]);
                    let group = bind(device, &self.down, &[&d, &p.tmp, dst]);
                    dispatch_2d(encoder, &self.down, &group, [p.w.div_ceil(32), p.h.div_ceil(8)]);
                    p.cur = 1 - p.cur;
                }
                // A fill is the table pass over every row with every entry `c`.
                Pass::Fill(c) => self.lut(device, encoder, &[*c; 256], u32::MAX, 0),
                Pass::Lut { lut, rows, cols } => self.lut(device, encoder, lut, *rows, *cols),
            }
        }
        if let Some(present) = &script.present {
            self.present = Some(present.clone());
        }
        // Maps the visualization no longer holds can never come again.
        self.maps.retain(|_, (m, _)| Map::strong_count(m) > 1);
        Ok(())
    }

    /// The edge strips (`rows` at the top and bottom, `cols` at the sides) through `lut`.
    fn lut(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        lut: &[u8; 256],
        rows: u32,
        cols: u32,
    ) {
        let Some(p) = &self.pics else { return };
        let rows = rows.min(p.h);
        let data: Vec<u32> = [p.w, p.h, rows, cols].into_iter().chain(lut.iter().map(|&v| v as u32)).collect();
        let data = storage(device, "lut", &data);
        let group = bind(device, &self.lut, &[&data, &p.pic[p.cur]]);
        dispatch(encoder, &self.lut, &group, p.w * p.h);
    }

    fn reset(&mut self, device: &wgpu::Device, w: u32, h: u32) {
        let buffer = |label, size: u64, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size.max(4),
                usage,
                mapped_at_creation: false,
            })
        };
        let n = (w * h) as u64 * 4;
        let pic = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let stride = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        // New buffers are zeroed: the pictures start at index 0.
        self.pics = Some(Pics {
            w,
            h,
            pic: [buffer("picture", n, pic), buffer("picture", n, pic)],
            cur: 0,
            tmp: buffer("blur", n, wgpu::BufferUsages::STORAGE),
            out: buffer("frame", stride as u64 * h as u64, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC),
            stride,
        });
    }

    /// `map` on the GPU, uploaded the first time.
    fn map(&mut self, device: &wgpu::Device, map: &Map, n: usize) -> wgpu::Buffer {
        assert_eq!(map.len(), n, "a map of the picture's size");
        let key = Map::as_ptr(map) as usize;
        let (_, buf) = self.maps.entry(key).or_insert_with(|| {
            let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("map"),
                contents: bytemuck::cast_slice(map.as_slice()),
                usage: wgpu::BufferUsages::STORAGE,
            });
            (map.clone(), buf)
        });
        buf.clone()
    }

    /// Pixel writes, sorted by pixel (each pixel's in the order drawn; `runs`, from
    /// `base`, where each pixel's start): one invocation a pixel.
    fn writes(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        writes: &[[u32; 2]],
        runs: &[u32],
        base: usize,
    ) {
        let Some(p) = &self.pics else { return };
        if writes.is_empty() {
            return;
        }
        let _t = wmpvis_core::profile::span("gpu: writes");
        let count = runs.len() as u32;
        self.runs.clear();
        self.runs.extend(runs.iter().map(|&r| r - base as u32));
        self.runs.push(writes.len() as u32);
        let data = storage(device, "writes", &[0, count]);
        let w = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("writes"),
            contents: bytemuck::cast_slice(writes),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let r = storage(device, "runs", &self.runs);
        let group = bind(device, &self.writes, &[&data, &w, &r, &p.pic[p.cur]]);
        dispatch(encoder, &self.writes, &group, count);
    }

    /// Colours the picture into `presenter`'s frame (as the last script presented
    /// it); false if there is nothing to show yet.
    pub fn colour(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, presenter: &mut Presenter) -> bool {
        let Some((out, stride, size)) = self.colour_into(device, encoder) else { return false };
        presenter.copy_frame(device, encoder, out, stride, size);
        true
    }

    /// Colours the picture shown into its frame buffer: that, its row stride and
    /// its size.
    fn colour_into(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Option<(&wgpu::Buffer, u32, [u32; 2])> {
        match self.present.as_ref()? {
            present @ Present::Indexed { .. } => {
                let p = self.pics.as_ref()?;
                let data = storage(device, "colour", &colour_data(p, present));
                let group = bind(device, &self.colour, &[&data, &p.pic[p.cur], &p.out]);
                dispatch(encoder, &self.colour, &group, p.w * p.h);
                Some((&p.out, p.stride, [p.w, p.h]))
            }
            &Present::Colour { pic, flip, black } => {
                let c = self.cpics.as_ref()?;
                c.colour(device, encoder, &self.rgb, pic, flip, black);
                Some((&c.out, c.stride, [c.w, c.h]))
            }
        }
    }

    /// Reads the picture back (for checks): one byte a pixel.
    pub fn read_picture(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Vec<u8>> {
        let p = self.pics.as_ref()?;
        let words: Vec<u32> = read(device, queue, &p.pic[p.cur], (p.w * p.h) as u64 * 4);
        Some(words.into_iter().map(|v| v as u8).collect())
    }

    /// Reads colour picture `pic` back (for checks).
    pub fn read_colour(&self, device: &wgpu::Device, queue: &wgpu::Queue, pic: u8) -> Option<Vec<[u16; 4]>> {
        let c = self.cpics.as_ref()?;
        let words: Vec<u32> = read(device, queue, &c.pic[pic as usize], (c.w * c.h) as u64 * 8);
        Some(words.chunks(2).map(|v| [v[0] as u16, (v[0] >> 16) as u16, v[1] as u16, (v[1] >> 16) as u16]).collect())
    }

    /// Colours the picture and reads the frame back (for checks): `w`×`h`
    /// 0x00RRGGBB pixels.
    pub fn read_frame(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Vec<u32>> {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("colour") });
        let (out, stride, [w, h]) = self.colour_into(device, &mut encoder)?;
        queue.submit([encoder.finish()]);
        let rows: Vec<u32> = read(device, queue, out, stride as u64 * h as u64);
        let s = (stride / 4) as usize;
        Some(rows.chunks(s).flat_map(|r| r[..w as usize].iter().copied()).collect())
    }
}

/// The colour pass's data: w, h, stride (words), fill?, fill, flip, the palette.
fn colour_data(p: &Pics, present: &Present) -> Vec<u32> {
    let Present::Indexed { lut, fill, flip } = present else { unreachable!("an indexed picture's") };
    [p.w, p.h, p.stride / 4, fill.is_some() as u32, fill.unwrap_or(0), *flip as u32]
        .into_iter()
        .chain(lut.iter().copied())
        .collect()
}

/// A read-only storage buffer of `data`.
fn storage(device: &wgpu::Device, label: &str, data: &[u32]) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::cast_slice(data),
        usage: wgpu::BufferUsages::STORAGE,
    })
}

/// `buffers` as bindings 0, 1, … of the pipeline's group 0.
fn bind(device: &wgpu::Device, pipeline: &wgpu::ComputePipeline, buffers: &[&wgpu::Buffer]) -> wgpu::BindGroup {
    let entries: Vec<wgpu::BindGroupEntry> = buffers
        .iter()
        .enumerate()
        .map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    })
}

/// `n` invocations, 256 a workgroup, in a grid at most 65535 wide.
fn dispatch(encoder: &mut wgpu::CommandEncoder, pipeline: &wgpu::ComputePipeline, group: &wgpu::BindGroup, n: u32) {
    if n == 0 {
        return;
    }
    let groups = n.div_ceil(256);
    let x = groups.min(65535);
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.dispatch_workgroups(x, groups.div_ceil(x), 1);
}

/// A grid of workgroups (`[x, y]`; y at most 65535, a picture's height in rows).
fn dispatch_2d(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::ComputePipeline,
    group: &wgpu::BindGroup,
    n: [u32; 2],
) {
    if n[0] == 0 || n[1] == 0 {
        return;
    }
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.dispatch_workgroups(n[0], n[1], 1);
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
