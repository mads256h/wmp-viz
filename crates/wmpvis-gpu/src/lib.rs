//! GPU presentation with `wgpu`: a visualization's frame into a window (or any
//! render target), laid out by [`wmpvis_core::present::Layout`] and picked pixel by
//! pixel by XP's `StretchBlt` rule in integer arithmetic (`present.wgsl`), so the
//! result is the CPU reference's ([`wmpvis_core::present::blit`]) byte for byte.
//! `tests/exact.rs` checks that on whatever adapter is there.
//!
//! The target must store bytes as written: a non-sRGB format (`Rgba8Unorm`,
//! `Bgra8Unorm`), or a non-sRGB view of an sRGB surface.

use wmpvis_core::Surface;
use wmpvis_core::present::Layout;

pub mod check;
pub mod indexed;
pub use indexed::Indexed;

/// Draws frames; one per target format.
pub struct Presenter {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    frame: Option<(wgpu::Texture, wgpu::BindGroup, [u32; 2])>,
    /// Reused mapped buffers the frame's rows are written into (`queue.write_texture`
    /// takes a new one each time: page faults on every frame, ~1 ms for 4 MB).
    belt: wgpu::util::StagingBelt,
}

impl Presenter {
    pub fn new(device: &wgpu::Device, target: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("present"),
            source: wgpu::ShaderSource::Wgsl(include_str!("present.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("present"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("present"),
            bind_group_layouts: &[Some(&layout)],
            ..Default::default()
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("present"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("present"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("present"),
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let belt = wgpu::util::StagingBelt::new(device.clone(), 16 << 20);
        Self { pipeline, layout, sampler, params, frame: None, belt }
    }

    /// Uploads `frame` (its bytes as they are) for this and later [`Presenter::draw`]s: the
    /// copy is recorded in `encoder`, before the draw. Submit it before the next upload.
    pub fn upload(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, frame: &Surface) {
        let size = [frame.width() as u32, frame.height() as u32];
        if size[0] == 0 || size[1] == 0 {
            return;
        }
        let texture = self.texture(device, size).clone();
        // Rows padded to the copy alignment.
        let row = size[0] as usize * 4;
        let stride = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
        let bytes = (stride * size[1] as usize) as u64;
        let slice = self.belt.allocate(
            wgpu::BufferSize::new(bytes).expect("non-empty"),
            wgpu::BufferSize::new(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64).expect("non-zero"),
        );
        let (buffer, offset) = (slice.buffer().clone(), slice.offset());
        {
            let mut view = slice.get_mapped_range_mut().expect("the belt maps its buffers");
            let src: &[u8] = bytemuck::cast_slice(frame.pixels());
            if stride == row {
                view.copy_from_slice(src);
            } else {
                for (y, s) in src.chunks_exact(row).enumerate() {
                    view.slice(y * stride..y * stride + row).copy_from_slice(s);
                }
            }
        }
        copy_rows(encoder, &buffer, offset, stride as u32, &texture, size);
        self.belt.finish_and_recall_on_submit(encoder);
    }

    /// The frame from a buffer already on the GPU: `size` pixels (0x00RRGGBB words),
    /// rows `stride` bytes apart (a multiple of 256).
    pub fn copy_frame(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        buffer: &wgpu::Buffer,
        stride: u32,
        size: [u32; 2],
    ) {
        if size[0] == 0 || size[1] == 0 {
            return;
        }
        let texture = self.texture(device, size).clone();
        copy_rows(encoder, buffer, 0, stride, &texture, size);
    }

    /// The frame's texture, made for `size` if it is not that size.
    fn texture(&mut self, device: &wgpu::Device, size: [u32; 2]) -> &wgpu::Texture {
        if self.frame.as_ref().is_none_or(|f| f.2 != size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("frame"),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("present"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                    wgpu::BindGroupEntry { binding: 1, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                ],
            });
            self.frame = Some((texture, group, size));
        }
        &self.frame.as_ref().expect("made").0
    }

    /// Draws the uploaded frame into `view` (the whole target, `layout.window` in
    /// size). `smooth` samples between pixels instead of XP's pick (for enhanced
    /// frames made smaller than the window).
    pub fn draw(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        layout: &Layout,
        smooth: bool,
    ) {
        let [sw, sh] = layout.src;
        let p: [u32; 12] = [
            layout.rect[0],
            layout.rect[1],
            layout.rect[2],
            layout.rect[3],
            layout.crop[0],
            layout.crop[1],
            layout.crop[2],
            layout.crop[3],
            sw,
            sh,
            smooth as u32,
            0,
        ];
        queue.write_buffer(&self.params, 0, bytemuck::cast_slice(&p));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("present"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        // Without a frame yet (or an empty one) the target stays black.
        if let Some((_, group, size)) = &self.frame
            && *size == layout.src
            && layout.rect[2] > 0
            && layout.rect[3] > 0
        {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

/// Rows of pixels from a buffer into a texture.
fn copy_rows(
    encoder: &mut wgpu::CommandEncoder,
    buffer: &wgpu::Buffer,
    offset: u64,
    stride: u32,
    texture: &wgpu::Texture,
    size: [u32; 2],
) {
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo {
            buffer,
            layout: wgpu::TexelCopyBufferLayout { offset, bytes_per_row: Some(stride), rows_per_image: Some(size[1]) },
        },
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
    );
}

/// A device without a window, for tests and tools: the default adapter (`WGPU_BACKEND`
/// and `WGPU_ADAPTER_NAME` choose another), or none.
pub fn headless() -> Option<(wgpu::Device, wgpu::Queue, wgpu::AdapterInfo)> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::all());
    desc.flags = wgpu::InstanceFlags::from_env_or_default();
    let instance = wgpu::Instance::new(desc);
    let adapter = block_on(wgpu::util::initialize_adapter_from_env_or_default(&instance, None)).ok()?;
    let info = adapter.get_info();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("wmpvis headless"),
        required_limits: limits(&adapter),
        ..Default::default()
    }))
    .ok()?;
    Some((device, queue, info))
}

/// The limits to ask `adapter` for: enough for [`Indexed`] where it can run them
/// ([`indexed::supported`]), else WebGL 2's (presentation only).
pub fn limits(adapter: &wgpu::Adapter) -> wgpu::Limits {
    let have = adapter.limits();
    if indexed::supported(adapter) {
        wgpu::Limits {
            max_storage_buffer_binding_size: have.max_storage_buffer_binding_size,
            max_buffer_size: have.max_buffer_size,
            ..wgpu::Limits::downlevel_defaults().using_resolution(have)
        }
    } else {
        wgpu::Limits::downlevel_webgl2_defaults().using_resolution(have)
    }
}

/// Draws `frame` as laid out into an offscreen `Rgba8Unorm` target and reads it back:
/// `layout.window` rows of RGBA bytes.
pub fn render_rgba(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    presenter: &mut Presenter,
    frame: &Surface,
    layout: &Layout,
    smooth: bool,
) -> Vec<u8> {
    let [w, h] = layout.window;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("readback"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let row = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (row * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("readback") });
    presenter.upload(device, &mut encoder, frame);
    presenter.draw(queue, &mut encoder, &view, layout, smooth);
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
    let data = slice.get_mapped_range().expect("mapped");
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h as usize {
        out.extend_from_slice(&data[y * row as usize..][..(w * 4) as usize]);
    }
    out
}

/// Runs a future to completion on this thread (wgpu's native futures are ready at
/// once or need polling; this spins on a no-op waker).
pub fn block_on<F: Future>(f: F) -> F::Output {
    use std::task::{Context, Poll, Waker};
    let mut f = std::pin::pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}
