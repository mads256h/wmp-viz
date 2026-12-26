//! The window through the GPU (`wmpvis-gpu`): the frame uploaded when a new one is
//! rendered, laid out and picked exactly as the CPU path (`present.rs`) does, shown
//! with mailbox presentation where the driver has it (vsync otherwise). Fails (and
//! the app falls back to the CPU path) without a usable adapter.
//!
//! Enhanced mode's passes run here too (`wmpvis_gpu::Indexed`) for visualizations
//! that record them, once `wmpvis_gpu::check::selftest` has shown that this adapter
//! gives the CPU's pixels; their frames are then coloured on the GPU, never
//! uploaded.

use std::sync::Arc;

use winit::event_loop::ActiveEventLoop;
use winit::window::Window;
use wmpvis_core::Surface;
use wmpvis_core::present::Layout;
use wmpvis_core::record::Script;
use wmpvis_gpu::{Indexed, Presenter, block_on};

pub struct Gpu {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// The format drawn in: the surface's without sRGB encoding, so bytes go through
    /// unchanged.
    view_format: wgpu::TextureFormat,
    presenter: Presenter,
    /// The step whose frame is in the presenter.
    uploaded: Option<u64>,
    pub adapter: String,
    /// Enhanced passes (if this adapter passed the self-test), and whether the
    /// last step's frame is theirs.
    indexed: Option<Indexed>,
    scripted: bool,
    /// Whether the passes run here, or why not.
    pub passes: Result<(), String>,
    /// Whether the surface offers mailbox presentation (used when not unlocked).
    mailbox: bool,
}

impl Gpu {
    pub fn new(event_loop: &ActiveEventLoop, window: Arc<Window>, passes: bool) -> Result<Self, String> {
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
            required_limits: wmpvis_gpu::limits(&adapter),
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
        let mailbox = caps.present_modes.contains(&wgpu::PresentMode::Mailbox);
        config.present_mode = if mailbox { wgpu::PresentMode::Mailbox } else { wgpu::PresentMode::AutoVsync };
        config.desired_maximum_frame_latency = 1;
        surface.configure(&device, &config);
        let presenter = Presenter::new(&device, view_format);
        let passes = if !passes {
            Err("--cpu-passes".into())
        } else if !wmpvis_gpu::indexed::supported(&adapter) {
            Err("the adapter has no compute shaders".into())
        } else {
            wmpvis_gpu::check::selftest(&device, &queue).map_err(|e| format!("the self-test failed: {e}"))
        };
        let indexed = passes.is_ok().then(|| Indexed::new(&device));
        let adapter = format!("{} ({:?}, {:?})", info.name, info.backend, config.present_mode);
        Ok(Self {
            surface,
            device,
            queue,
            config,
            view_format,
            presenter,
            uploaded: None,
            adapter,
            indexed,
            scripted: false,
            passes,
            mailbox,
        })
    }

    /// Vsync (presenting waits for the display: unlocked frame rate) or not (the
    /// newest frame replaces any waiting, where the surface can).
    pub fn set_vsync(&mut self, on: bool) {
        let mode = if on {
            wgpu::PresentMode::Fifo
        } else if self.mailbox {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::AutoVsync
        };
        if self.config.present_mode != mode {
            self.config.present_mode = mode;
            self.surface.configure(&self.device, &self.config);
        }
    }

    /// Whether enhanced passes can run here.
    pub fn runs_passes(&self) -> bool {
        self.indexed.is_some()
    }

    /// After each step: runs what it recorded (`None` if it drew on the CPU). False
    /// if it cannot (its pictures are too large here): draw on the CPU instead.
    pub fn run(&mut self, script: Option<Script>) -> bool {
        self.scripted = false;
        let (Some(ix), Some(script)) = (&mut self.indexed, script) else { return true };
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("passes") });
        if let Err(e) = ix.run(&self.device, &mut encoder, &script) {
            eprintln!("enhanced passes on the CPU: {e}");
            return false;
        }
        self.queue.submit([encoder.finish()]);
        self.scripted = true;
        true
    }

    /// Shows the frame of step `step` (`frame`, unless the step's passes ran here) in
    /// the window, `zoom` the part shown, and the parameter panel over it.
    pub fn draw(
        &mut self,
        frame: &Surface,
        step: u64,
        (w, h): (u32, u32),
        zoom: Option<[i32; 4]>,
        panel: Option<&mut crate::panel::Panel>,
    ) {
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
        let scripted = self.scripted.then(|| self.indexed.as_ref().and_then(|ix| ix.size())).flatten();
        let [fw, fh] = scripted.unwrap_or([frame.width() as u32, frame.height() as u32]);
        let layout = Layout::new(fw as usize, fh as usize, w as usize, h as usize, zoom);
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        if self.uploaded != Some(step) {
            match (&mut self.indexed, scripted) {
                (Some(ix), Some(_)) => {
                    ix.colour(&self.device, &mut encoder, &mut self.presenter);
                }
                _ => self.presenter.upload(&self.device, &mut encoder, frame),
            }
            self.uploaded = Some(step);
        }
        self.presenter.draw(&self.queue, &mut encoder, &view, &layout, false);
        if let Some(p) = panel {
            p.paint(&self.device, &self.queue, &mut encoder, &view, self.view_format, (w, h));
        }
        self.queue.submit([encoder.finish()]);
        // Without polling, finished work is never noticed: the upload buffers would
        // not come back for reuse (a new one per frame).
        let _ = self.device.poll(wgpu::PollType::Poll);
        self.queue.present(texture);
    }
}
