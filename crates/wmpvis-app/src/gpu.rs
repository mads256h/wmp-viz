//! The window through the GPU (`wmpvis-gpu`): the frame uploaded when a new one is
//! rendered, laid out and picked exactly as the CPU path (`present.rs`) does, shown
//! with mailbox presentation where the driver has it (vsync otherwise). Fails (and
//! the app falls back to the CPU path) without a usable adapter.

use std::sync::Arc;

use winit::event_loop::ActiveEventLoop;
use winit::window::Window;
use wmpvis_core::Surface;
use wmpvis_core::present::Layout;
use wmpvis_gpu::{Presenter, block_on};

pub struct Gpu {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// The format drawn in: the surface's without sRGB encoding, so bytes go through
    /// unchanged.
    view_format: wgpu::TextureFormat,
    presenter: Presenter,
    /// The step whose frame is uploaded.
    uploaded: Option<u64>,
    pub adapter: String,
}

impl Gpu {
    pub fn new(event_loop: &ActiveEventLoop, window: Arc<Window>) -> Result<Self, String> {
        let mut desc = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(event_loop.owned_display_handle()));
        desc.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
        desc.flags = wgpu::InstanceFlags::from_env_or_default();
        let instance = wgpu::Instance::new(desc);
        let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            // The fast GPU unless WGPU_POWER_PREF says otherwise: an integrated GPU
            // that does not drive the display can leave the window black (seen with
            // RADV under Wayland on a desktop whose screen is on an NVIDIA card).
            power_preference: wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::HighPerformance),
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let info = adapter.get_info();
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("wmpvis"),
            required_limits: wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("the surface does not work with this adapter")?;
        let caps = surface.get_capabilities(&adapter);
        // Bytes as they are: a format without sRGB encoding, or a plain view of one.
        let format = caps.formats.iter().copied().find(|f| f.remove_srgb_suffix() == *f).unwrap_or(config.format);
        config.format = format;
        let view_format = format.remove_srgb_suffix();
        if view_format != format {
            config.view_formats = vec![view_format];
        }
        config.present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::AutoVsync
        };
        config.desired_maximum_frame_latency = 1;
        surface.configure(&device, &config);
        let presenter = Presenter::new(&device, view_format);
        let adapter = format!("{} ({:?}, {:?})", info.name, info.backend, config.present_mode);
        Ok(Self { surface, device, queue, config, view_format, presenter, uploaded: None, adapter })
    }

    /// Shows `frame` (rendered at step `step`) in the window, `zoom` the part shown.
    pub fn draw(&mut self, frame: &Surface, step: u64, (w, h): (u32, u32), zoom: Option<[i32; 4]>) {
        if w == 0 || h == 0 {
            return;
        }
        if (self.config.width, self.config.height) != (w, h) {
            self.config.width = w;
            self.config.height = h;
            self.surface.configure(&self.device, &self.config);
        }
        let texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
            // Timeout, occluded: try again with the next frame.
            _ => return,
        };
        let view = texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor { format: Some(self.view_format), ..Default::default() });
        let layout = Layout::new(frame.width(), frame.height(), w as usize, h as usize, zoom);
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        if self.uploaded != Some(step) {
            self.presenter.upload(&self.device, &mut encoder, frame);
            self.uploaded = Some(step);
        }
        self.presenter.draw(&self.queue, &mut encoder, &view, &layout, false);
        self.queue.submit([encoder.finish()]);
        // Without polling, finished work is never noticed: the upload buffers would
        // not come back for reuse (a new one per frame).
        let _ = self.device.poll(wgpu::PollType::Poll);
        self.queue.present(texture);
    }
}
