//! `wmpvis`: plays the visualizations to whatever audio the system is playing.
//!
//! Platform-neutral by construction: winit for the window and input, the GPU
//! (`wgpu`, `gpu.rs`) to put the frame on screen, or softbuffer where there is no
//! usable GPU (`present.rs`; both pick the same pixels), cpal for audio. The only
//! platform-specific code is choosing the loopback device (`capture.rs`).

mod capture;
mod gpu;
mod panel;
mod present;

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use capture::{Capture, Source};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};
use wmpvis_core::alchemy::Alchemy;
use wmpvis_core::catalog::Kind;
use wmpvis_core::live::LiveAnalyzer;
use wmpvis_core::pace::Pacer;
use wmpvis_core::{PlayState, TimedLevel, Visualization};

const USAGE: &str = "\
usage: wmpvis [options]

  --vis NAME        alchemy (default), bars (Bars and Waves), spikes, particle, plenoptic,
                    ambience, battery, or scope (debug view of the audio data)
  --preset N        start with preset N (Bars and Waves: 0 Bars, 1 Ocean Mist, 2 Fire Storm, 3 Scope;
                    Spikes: 0 Spike, 1 Amoeba; Particle: 0 Particle, 1 Rotating Particle;
                    Plenoptic: 0 Random, 1 Smokey Circles, 2 Smokey Lines, 3 Vox, 4 Flame, 5 Fountain,
                    6 Spyro; Ambience: 0 Random, 1 Swirl, 2 Warp, 3 Anon, 4 Falloff, 5 Water,
                    6 Bubble, 7 Dizzy, 8 Windmill, 9 Niagara, 10 Blender, 11 X Marks the Spot,
                    12 Down the Drain, 13 Thingus; Battery: 0 Randomization, 1-25 the stock presets)
  --resolution N    Battery's render size: 0 256x192, 1 384x288 (default), 2 512x384
  --seed N          seed for the visualization's rand() (default: current time, like the original)
  --effects LIST    Alchemy: only use these effects (registry indices, e.g. 0,4 = Shift + SuperStar;
                    0 Shift, 3 WonderWave, 4 SuperStar, 5 BassBounce, 6 AtomBalls). A debugging aid
  --bass-bounce     enhancement: zoom in on the bass as Alchemy's BassBounce intended (WMP9 never
                    showed it; see docs/re/alchemy-bassbounce.md)
  --enhanced        enhanced mode: full window resolution, sizes as in the original, known bugs
                    fixed (docs/re/enhancements.md); implies --fixed-bins. Visualizations without
                    one yet stay original
  --fixed-bins      enhancement: spectrum bins 21.5 Hz apart whatever the sample rate (WMP gave
                    every visualization bins of rate/2048 Hz; see docs/re/enhancements.md)
  --fps F           render rate (default 30)
  --unlocked        enhancement, in enhanced mode: render at the display's refresh rate (vsync)
                    with motion at the original's speed (docs/re/enhancements.md); key U
  --panel           start with the parameter panel open (key O; GPU drawing only): edit the
                    visualization's settings and save presets of your own
  --mic             capture the default input device instead of what is playing
  --device TEXT     capture the first input device whose name or id contains TEXT
  --list-devices    list input devices and exit
  --cpu-present     draw the window on the CPU (softbuffer) instead of the GPU (WGPU_POWER_PREF=low
                    picks an integrated GPU, WGPU_BACKEND a backend: vulkan, metal, dx12, gl)
  --cpu-passes      enhanced mode's full-frame passes on the CPU even where the GPU can run them
  --verbose         print audio statistics once per second

keys: V next visualization, P next preset, R next render size (Battery), E enhanced mode, U unlocked frame rate (enhanced), O parameter panel (GPU), F / F11 / double click fullscreen, Esc leave fullscreen, Q quit";

/// The visualization `kind` as `catalog::Kind::create` makes it, Alchemy limited to
/// the effects in `effects` (a bit mask of registry indices) if given.
fn create(kind: Kind, seed: u32, effects: Option<u32>, preset: usize) -> Box<dyn Visualization> {
    if let (Kind::Alchemy, Some(mask)) = (kind, effects) {
        let mut a = Alchemy::new(seed);
        // Like the harness's --effects: an unused type, so no render step picks them.
        for (i, e) in a.effects.iter_mut().enumerate() {
            if mask & (1 << i) == 0 {
                e.base_mut().kind = 0x7fff;
            }
        }
        return Box::new(a);
    }
    kind.create(seed, preset)
}

struct Options {
    vis: Kind,
    seed: Option<u32>,
    /// Bit mask of Alchemy registry indices to keep.
    effects: Option<u32>,
    /// Preset to start with (WMP's default is 0).
    preset: usize,
    /// Render size, for visualizations that offer a choice.
    resolution: Option<usize>,
    /// Enhanced mode (`Visualization::set_enhanced`).
    enhanced: bool,
    /// Enhancement: apply BassBounce's zoom, which the original never showed.
    bass_bounce: bool,
    /// Enhancement: the spectrum at fixed 44.1 kHz bin spacing (the DMO's spectrum
    /// A) instead of the rate-dependent one WMP gave every visualization.
    fixed_bins: bool,
    fps: f64,
    /// Smooth motion at the display's rate (applies in enhanced mode).
    unlocked: bool,
    panel: bool,
    source: Source,
    verbose: bool,
    cpu_present: bool,
    cpu_passes: bool,
}

fn parse_args() -> Result<Option<Options>, String> {
    let mut o = Options {
        vis: Kind::Alchemy,
        seed: None,
        effects: None,
        preset: 0,
        resolution: None,
        enhanced: false,
        fixed_bins: false,
        bass_bounce: false,
        fps: 30.0,
        unlocked: false,
        panel: false,
        source: Source::Playback,
        verbose: false,
        cpu_present: false,
        cpu_passes: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--vis" => {
                let v = value()?;
                o.vis = Kind::from_id(&v).ok_or(format!("unknown visualization {v:?}"))?;
            }
            "--seed" => o.seed = Some(value()?.parse().map_err(|_| "bad --seed")?),
            "--bass-bounce" => o.bass_bounce = true,
            "--fixed-bins" => o.fixed_bins = true,
            "--enhanced" => o.enhanced = true,
            "--preset" => o.preset = value()?.parse().map_err(|_| "bad --preset")?,
            "--resolution" => o.resolution = Some(value()?.parse().ok().filter(|&r| r <= 2).ok_or("bad --resolution")?),
            "--effects" => {
                let mut mask = 0u32;
                for part in value()?.split(',') {
                    let i: u32 = part.trim().parse().ok().filter(|&i| i < 32).ok_or("bad --effects")?;
                    mask |= 1 << i;
                }
                o.effects = Some(mask);
            }
            "--fps" => o.fps = value()?.parse().ok().filter(|f: &f64| *f > 0.0).ok_or("bad --fps")?,
            "--mic" => o.source = Source::DefaultInput,
            "--unlocked" => o.unlocked = true,
            "--panel" => o.panel = true,
            "--verbose" => o.verbose = true,
            "--cpu-present" => o.cpu_present = true,
            "--cpu-passes" => o.cpu_passes = true,
            "--device" => o.source = Source::Named(value()?),
            "--list-devices" => {
                capture::list_devices()?;
                return Ok(None);
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(None);
            }
            _ => return Err(format!("unknown option {a}\n\n{USAGE}")),
        }
    }
    Ok(Some(o))
}

fn time_seed() -> u32 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0)
}

/// What exists only while there is a window.
struct Gfx {
    window: Arc<Window>,
    screen: Screen,
}

/// How frames reach the window.
enum Screen {
    Gpu(Box<gpu::Gpu>),
    Cpu { surface: softbuffer::Surface<Arc<Window>, Arc<Window>>, scaler: present::Scaler },
}

struct App {
    options: Options,
    capture: Result<Capture, String>,
    vis: Box<dyn Visualization>,
    kind: Kind,
    /// WMP's analysis, fed with the captured audio.
    live: Option<LiveAnalyzer>,
    levels: TimedLevel,
    samples: Vec<f32>,
    frames_seen: u64,
    /// When audio last arrived.
    last_audio: Option<Instant>,
    /// Ticks since the last `--verbose` line that got new audio.
    fresh_ticks: u32,
    frame: u64,
    period: Duration,
    next_tick: Instant,
    gfx: Option<Gfx>,
    last_click: Option<Instant>,
    /// Render and present times over the current second, for the title.
    render_ms: Timing,
    present_ms: Timing,
    /// The last second's, as shown.
    timing: String,
    /// Whether the last step's enhanced passes ran on the GPU.
    scripted: bool,
    /// Smooth motion while it applies (unlocked, enhanced): renders per shown frame.
    pacer: Option<Pacer>,
    /// When the title's timing was last updated, and the seconds before that
    /// (the pacer's clock is their sum plus the time since).
    stats_at: Instant,
    clock_base: f64,
    /// Frames shown since then.
    shown: u32,
    /// The parameter panel (O), on the GPU path.
    panel: Option<panel::Panel>,
}

/// Frame times collected over a second: mean and worst.
#[derive(Default)]
struct Timing {
    sum: f64,
    max: f64,
    n: u32,
}

impl Timing {
    fn add(&mut self, since: Instant) {
        let ms = since.elapsed().as_secs_f64() * 1e3;
        self.sum += ms;
        self.max = self.max.max(ms);
        self.n += 1;
    }

    /// "mean (max)" in ms, and starts over.
    fn take(&mut self) -> String {
        let t = std::mem::take(self);
        if t.n == 0 { "–".into() } else { format!("{:.1} ms (max {:.1})", t.sum / t.n as f64, t.max) }
    }
}

impl App {
    fn new(options: Options) -> Self {
        let capture = Capture::open(&options.source);
        let live = match &capture {
            Ok(c) => {
                eprintln!("capturing {} at {} Hz, {} channel(s)", c.description, c.sample_rate, c.channels);
                match LiveAnalyzer::new(c.sample_rate, c.channels) {
                    Ok(mut l) => {
                        l.variable_freq_step = options.fixed_bins || options.enhanced;
                        Some(l)
                    }
                    Err(e) => {
                        eprintln!("WMP's analysis cannot take this format: {e:?}");
                        None
                    }
                }
            }
            Err(e) => {
                eprintln!("audio capture failed: {e}");
                None
            }
        };
        let kind = options.vis;
        let mut vis = create(kind, options.seed.unwrap_or_else(time_seed), options.effects, options.preset);
        if let Some(r) = options.resolution {
            vis.set_resolution(r);
        }
        vis.set_enhanced(options.enhanced);
        Self {
            vis,
            kind,
            capture,
            live,
            levels: TimedLevel::default(),
            samples: Vec::new(),
            frames_seen: 0,
            last_audio: None,
            fresh_ticks: 0,
            frame: 0,
            period: Duration::from_secs_f64(1.0 / options.fps),
            next_tick: Instant::now(),
            gfx: None,
            last_click: None,
            render_ms: Timing::default(),
            present_ms: Timing::default(),
            timing: String::new(),
            scripted: false,
            pacer: None,
            clock_base: 0.0,
            stats_at: Instant::now(),
            shown: 0,
            panel: None,
            options,
        }
    }

    /// Whether smooth motion applies: unlocked, and enhanced mode on and offered.
    fn unlocked(&self) -> bool {
        self.options.unlocked && self.options.enhanced && self.vis.enhanced()
    }

    /// After anything that changes whether smooth motion applies: the step, the
    /// analysis (a fresh window each render) and the presentation (vsync).
    fn apply_pace(&mut self) {
        let on = self.unlocked();
        if on != self.pacer.is_some() {
            self.pacer = on.then(|| {
                let hz = self
                    .gfx
                    .as_ref()
                    .and_then(|g| g.window.current_monitor())
                    .and_then(|m| m.refresh_rate_millihertz());
                Pacer::new(hz.map_or(60.0, |mhz| mhz as f64 / 1000.0))
            });
        }
        self.vis.set_step(self.pacer.as_ref().map_or(1.0, |p| p.step()));
        if let Some(live) = &mut self.live {
            live.set_fresh(on);
        }
        if let Some(Gfx { screen: Screen::Gpu(gpu), .. }) = &mut self.gfx {
            gpu.set_vsync(on);
        }
        if let Some(g) = &self.gfx {
            g.window.request_redraw();
        }
        self.next_tick = Instant::now();
        self.update_title();
    }

    /// Unlocked: one shown frame's renders, then the frame (at the display's rate:
    /// presenting waits for vsync).
    fn smooth_frame(&mut self) {
        let Some(p) = &mut self.pacer else { return };
        let (n, changed) = p.frame(self.stats_at.elapsed().as_secs_f64() + self.clock_base);
        if let Some(step) = changed {
            self.vis.set_step(step);
        }
        for _ in 0..n {
            self.tick();
        }
        self.redraw();
        self.shown += 1;
        self.stats();
        if self.vsynced()
            && let Some(g) = &self.gfx
        {
            g.window.request_redraw();
        }
    }

    /// Once a second: the title's timing (and `--verbose`'s line).
    fn stats(&mut self) {
        let t = self.stats_at.elapsed();
        if t < Duration::from_secs(1) {
            return;
        }
        let (r, p) = (self.render_ms.take(), self.present_ms.take());
        let fps = std::mem::take(&mut self.shown) as f64 / t.as_secs_f64();
        self.clock_base += t.as_secs_f64();
        self.stats_at = Instant::now();
        self.timing = format!(" — {fps:.0} fps, render {r}, present {p}");
        self.update_title();
        if self.options.verbose {
            self.print_stats();
        }
    }

    fn title(&self) -> String {
        let source = match &self.capture {
            Ok(c) => match c.error() {
                Some(e) => format!("audio error: {e}"),
                None => c.description.clone(),
            },
            Err(e) => format!("no audio: {e}"),
        };
        let custom = self.panel.as_ref().and_then(|p| p.active.clone());
        let preset = custom
            .or_else(|| self.vis.preset_names().get(self.vis.current_preset()).map(|p| p.to_string()))
            .map(|p| format!(": {p}"));
        let size = self.vis.resolutions().get(self.vis.resolution()).filter(|_| self.vis.resolutions().len() > 1);
        let size = size.map(|(w, h)| format!(" ({w}×{h})")).unwrap_or_default();
        let unlocked = if self.unlocked() { ", unlocked" } else { "" };
        let mode = match (self.options.enhanced, self.vis.enhanced()) {
            (true, true) if self.scripted => format!(" [enhanced, GPU{unlocked}]"),
            (true, true) => format!(" [enhanced{unlocked}]"),
            (true, false) => " [enhanced: not available, original shown]".into(),
            _ => String::new(),
        };
        format!("{}{}{size}{mode} — {source}{}", self.vis.title(), preset.unwrap_or_default(), self.timing)
    }

    /// One render step at the fixed frame rate.
    fn tick(&mut self) {
        // Like WMP, render only while audio is playing: when the capture stops
        // delivering (nothing plays and the sink suspends) the picture holds.
        // Audio arrives in chunks, so "playing" means "arrived recently".
        if let Ok(c) = &self.capture {
            let seen = c.take(&mut self.samples);
            if seen != self.frames_seen {
                self.frames_seen = seen;
                self.last_audio = Some(Instant::now());
                self.fresh_ticks += 1;
            }
            if let Some(live) = &mut self.live {
                live.push(&self.samples);
            }
        }
        let playing = self.last_audio.is_some_and(|t| t.elapsed() < Duration::from_millis(500));
        let state = if playing { PlayState::Playing } else { PlayState::Paused };
        // Like WMP's host: the analyser's frame at the clock, or silence (stopped)
        // while it has none yet.
        self.levels = match &mut self.live {
            Some(live) => live.levels(state),
            None => TimedLevel { state, ..TimedLevel::default() },
        };
        if let Some(g) = &self.gfx {
            let size = g.window.inner_size();
            self.vis.resize(size.width as usize, size.height as usize);
        }
        let t0 = Instant::now();
        self.vis.render(&self.levels);
        let script = self.vis.take_script();
        let scripted = script.is_some();
        if let Some(Gfx { screen: Screen::Gpu(gpu), .. }) = &mut self.gfx
            && !gpu.run(script)
        {
            self.vis.set_recording(false);
        }
        if scripted != self.scripted {
            self.scripted = scripted;
            self.update_title();
        }
        self.render_ms.add(t0);
        self.vis.idle();
        self.frame += 1;
    }

    /// `--verbose`: what the visualization is being fed.
    fn print_stats(&mut self) {
        let l = &self.levels;
        let wave_peak = l.waveform.iter().flatten().map(|&v| (v as i32 - 128).abs()).max().unwrap_or(0);
        let (bin, peak) =
            l.frequency[0].iter().enumerate().rev().max_by_key(|&(_, v)| *v).map(|(i, &v)| (i, v)).unwrap();
        eprintln!(
            "frame {} {:?}: waveform peak {wave_peak}/128, spectrum peak {peak} at bin {bin} (~{} Hz), audio frames {}, {} of the last {} ticks had new audio",
            self.frame,
            l.state,
            self.live.as_ref().map_or(0, |l| l.bin_hz(bin) as u64),
            self.frames_seen,
            std::mem::take(&mut self.fresh_ticks),
            (self.options.fps as u64).max(1),
        );
    }

    fn next_vis(&mut self) {
        let i = Kind::ALL.iter().position(|&k| k == self.kind).unwrap_or(0);
        self.kind = Kind::ALL[(i + 1) % Kind::ALL.len()];
        self.vis = create(self.kind, time_seed(), self.options.effects, 0);
        if let Some(p) = &mut self.panel {
            p.active = None;
        }
        self.vis.set_enhanced(self.options.enhanced);
        self.set_recording();
        self.pacer = None;
        self.apply_pace();
    }

    fn next_preset(&mut self) {
        let n = self.vis.preset_names().len();
        // The next preset that can be selected (Battery's are not all ported).
        let cur = self.vis.current_preset();
        if let Some(p) = &mut self.panel {
            p.active = None;
        }
        if (1..=n).any(|k| self.vis.select_preset((cur + k) % n)) {
            self.update_title();
        }
    }

    fn toggle_enhanced(&mut self) {
        let on = !self.options.enhanced;
        self.options.enhanced = on;
        self.vis.set_enhanced(on);
        if let Some(live) = &mut self.live {
            live.variable_freq_step = self.options.fixed_bins || on;
        }
        self.apply_pace();
    }

    fn toggle_unlocked(&mut self) {
        self.options.unlocked = !self.options.unlocked;
        self.apply_pace();
    }

    fn next_resolution(&mut self) {
        let n = self.vis.resolutions().len();
        if n > 1 && self.vis.set_resolution((self.vis.resolution() + 1) % n) {
            self.update_title();
        }
    }

    /// Enhanced passes recorded for the GPU where it runs them.
    fn set_recording(&mut self) {
        let on = matches!(&self.gfx, Some(Gfx { screen: Screen::Gpu(g), .. }) if g.runs_passes());
        self.vis.set_recording(on);
    }

    /// Whether presenting waits for the display (the GPU's surface with vsync).
    fn vsynced(&self) -> bool {
        matches!(&self.gfx, Some(Gfx { screen: Screen::Gpu(_), .. }))
    }

    fn update_title(&self) {
        if let Some(g) = &self.gfx {
            g.window.set_title(&self.title());
        }
    }

    fn toggle_fullscreen(&self) {
        if let Some(g) = &self.gfx {
            let full = g.window.fullscreen().is_some();
            g.window.set_fullscreen(if full { None } else { Some(Fullscreen::Borderless(None)) });
        }
    }

    /// The panel (O), on the GPU path; tells why not otherwise.
    fn toggle_panel(&mut self) {
        match (&mut self.panel, &self.gfx) {
            (Some(p), Some(g)) => {
                p.open = !p.open;
                g.window.request_redraw();
            }
            _ => eprintln!("the parameter panel draws on the GPU only (not with --cpu-present or without a GPU)"),
        }
    }

    fn redraw(&mut self) {
        let mut changed = false;
        if let (Some(p), Some(g)) = (&mut self.panel, &self.gfx) {
            let c = p.run(&g.window, self.vis.as_mut(), self.kind.id());
            changed = c.preset;
            if c.repaint || c.preset {
                g.window.request_redraw();
            }
        }
        let Some(g) = &mut self.gfx else { return };
        let size = g.window.inner_size();
        let t0 = Instant::now();
        let zoom = if self.options.bass_bounce { self.vis.zoom_rect() } else { None };
        match &mut g.screen {
            Screen::Gpu(gpu) => {
                gpu.draw(self.vis.frame(), self.frame, (size.width, size.height), zoom, self.panel.as_mut())
            }
            Screen::Cpu { surface, scaler } => {
                let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
                    return;
                };
                if let Err(e) = surface.resize(w, h) {
                    eprintln!("resize: {e}");
                    return;
                }
                let mut buf = match surface.buffer_mut() {
                    Ok(b) => b,
                    Err(e) => {
                        eprintln!("buffer: {e}");
                        return;
                    }
                };
                scaler.blit(self.vis.frame(), zoom, &mut buf, w.get() as usize, h.get() as usize);
                if let Err(e) = buf.present() {
                    eprintln!("present: {e}");
                }
            }
        }
        self.present_ms.add(t0);
        if changed {
            self.update_title();
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        let f = self.vis.frame();
        let attrs = Window::default_attributes()
            .with_title(self.title())
            .with_inner_size(winit::dpi::LogicalSize::new(f.width() as f64 * 2.0, f.height() as f64 * 2.0));
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("cannot create a window: {e}");
                event_loop.exit();
                return;
            }
        };
        if !self.options.cpu_present {
            match gpu::Gpu::new(event_loop, window.clone(), !self.options.cpu_passes) {
                Ok(g) => {
                    eprintln!("drawing with the GPU: {}", g.adapter);
                    match &g.passes {
                        Ok(()) => eprintln!("enhanced passes on the GPU (self-test passed)"),
                        Err(e) => eprintln!("enhanced passes on the CPU: {e}"),
                    }
                    let mut p = panel::Panel::new(&window);
                    p.open = self.options.panel;
                    self.panel = Some(p);
                    self.gfx = Some(Gfx { window, screen: Screen::Gpu(Box::new(g)) });
                    self.set_recording();
                    self.apply_pace();
                    return;
                }
                Err(e) => eprintln!("no GPU ({e}): drawing on the CPU"),
            }
        }
        let surface =
            softbuffer::Context::new(window.clone()).and_then(|ctx| softbuffer::Surface::new(&ctx, window.clone()));
        match surface {
            Ok(surface) => {
                self.gfx = Some(Gfx { window, screen: Screen::Cpu { surface, scaler: present::Scaler::default() } });
                self.apply_pace();
            }
            Err(e) => {
                eprintln!("cannot draw to the window: {e}");
                event_loop.exit();
            }
        }
        self.next_tick = Instant::now();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // The panel first: what it takes (typing, clicks on it) goes no further.
        let mut taken = false;
        if let (Some(p), Some(g)) = (&mut self.panel, &self.gfx) {
            let (consumed, repaint) = p.on_event(&g.window, &event);
            taken = consumed
                || match event {
                    WindowEvent::KeyboardInput { .. } => p.wants_keyboard(),
                    WindowEvent::MouseInput { .. } => p.pointer_over(),
                    _ => false,
                };
            if repaint {
                g.window.request_redraw();
            }
        }
        if taken && matches!(event, WindowEvent::KeyboardInput { .. } | WindowEvent::MouseInput { .. }) {
            return;
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                if self.pacer.is_some() && self.vsynced() {
                    self.smooth_frame();
                } else {
                    self.redraw();
                }
            }
            // Lay the same frame out again at once rather than at the next step.
            WindowEvent::Resized(_) => {
                if let Some(g) = &self.gfx {
                    g.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput {
                event: KeyEvent { state: ElementState::Pressed, logical_key, .. }, ..
            } => match logical_key {
                Key::Named(NamedKey::Escape) => {
                    if let Some(g) = &self.gfx {
                        g.window.set_fullscreen(None);
                    }
                }
                Key::Named(NamedKey::F11) => self.toggle_fullscreen(),
                Key::Character(c) => match c.to_lowercase().as_str() {
                    "q" => event_loop.exit(),
                    "f" => self.toggle_fullscreen(),
                    "v" => self.next_vis(),
                    "p" => self.next_preset(),
                    "r" => self.next_resolution(),
                    "e" => self.toggle_enhanced(),
                    "u" => self.toggle_unlocked(),
                    "o" => self.toggle_panel(),
                    _ => {}
                },
                _ => {}
            },
            WindowEvent::MouseInput {
                state: ElementState::Pressed, button: winit::event::MouseButton::Left, ..
            } => {
                let now = Instant::now();
                if self.last_click.is_some_and(|t| now - t < Duration::from_millis(400)) {
                    self.toggle_fullscreen();
                    self.last_click = None;
                } else {
                    self.last_click = Some(now);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Unlocked on the GPU: redraws drive the renders, at vsync.
        if self.pacer.is_some() && self.vsynced() {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        let now = Instant::now();
        if now >= self.next_tick {
            // Unlocked on the CPU (no vsync to wait for): a frame per refresh, by
            // the clock. Otherwise one render per period. After a stall, skip ahead
            // rather than rendering a burst: the visualizations advance per frame.
            let period = match &self.pacer {
                Some(p) => Duration::from_secs_f64(1.0 / p.rate()),
                None => self.period,
            };
            if self.pacer.is_some() {
                self.smooth_frame();
            } else {
                self.tick();
                self.shown += 1;
                self.stats();
                if let Some(g) = &self.gfx {
                    g.window.request_redraw();
                }
            }
            self.next_tick += period;
            if self.next_tick < now {
                self.next_tick = now + period;
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_tick));
    }
}

fn main() {
    let options = match parse_args() {
        Ok(Some(o)) => o,
        Ok(None) => return,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let event_loop = match EventLoop::new() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot start the event loop: {e}");
            std::process::exit(1);
        }
    };
    let mut app = App::new(options);
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
