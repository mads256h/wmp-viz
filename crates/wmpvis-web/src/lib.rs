//! WebAssembly interface. Deliberately a plain C ABI over linear memory, so the
//! JS side (`web/main.js`) needs no generated glue.
//!
//! A session holds one visualization and WMP9's audio analysis (the Spectrum
//! Analyzer DMO, [`LiveAnalyzer`]), which survives switching visualizations:
//!
//! 1. `h = wmpvis_new()`, `wmpvis_set_audio_format(h, rate, channels)`,
//!    `wmpvis_set_vis(h, kind, seed, preset)`, `wmpvis_resize(h, w, h)`
//! 2. as audio arrives: write interleaved f32 samples to
//!    `wmpvis_audio_ptr(h, n)` and call `wmpvis_push_audio(h, n)`
//! 3. each frame: `wmpvis_render(h, state)`; then the page draws it with WebGL2:
//!    the frame's own pixels (`wmpvis_pixels_ptr`, `wmpvis_frame_width` ×
//!    `wmpvis_frame_height` × 4 bytes, B G R X) and where they go in the canvas
//!    (`wmpvis_layout`), XP's `StretchBlt` pick computed in the shader. Without
//!    WebGL2, `wmpvis_shown_rgba` lays the frame out on the CPU (the same pixels; the
//!    page's test compares the two) and `wmpvis_frame_rgba` gives it as it is.
//!
//! With WebGPU (`web/gpu.js`), enhanced passes run on the GPU:
//! `wmpvis_gpu_start(h, max_binding)` makes the visualization record them; after
//! each render `wmpvis_gpu_plan(h)` encodes what to run (see [`Gpu::encode`]), the
//! shaders from `wmpvis_shader`. `wmpvis_render_synth` renders the synthetic
//! signal's frames, for the page's check of its GPU against the CPU.
//!
//! Parameters (`wmpvis_params`, `wmpvis_set_param`) let the page edit a
//! visualization's settings; `wmpvis_params_save` and `wmpvis_params_load` write
//! and read them as text, for custom presets (see `wmpvis_core::params`).
//!
//! Threads: the page's threaded build (`wasm32-wasip1-threads`, shared memory, for
//! cross-origin isolated pages) spreads the CPU's work like the native build does.
//! `wmpvis_threads_start(n)` starts its helper threads (web workers, see
//! `web/threads.js`) once; `wmpvis_threads()` is how many threads work is spread
//! over (1 in the single-threaded build). See `wmpvis_core::par`.
//!
//! Text (titles, preset names) is returned as a length, the UTF-8 bytes at
//! `wmpvis_text_ptr(h)`; text going in is written to `wmpvis_text_in(h, n)`. Any call may grow the memory: views of it must be made
//! afresh after each.

use wmpvis_core::catalog::Kind;
use wmpvis_core::live::LiveAnalyzer;
use wmpvis_core::params;
use wmpvis_core::plan::{Bind, Cmd, Pipe, Plan, Planner, Res, Shown};
use wmpvis_core::present::{Layout, blit};
use wmpvis_core::record::Script;
use wmpvis_core::{PlayState, TimedLevel, Visualization};

pub struct Session {
    vis: Box<dyn Visualization>,
    live: Option<LiveAnalyzer>,
    /// Enhanced mode, kept across visualizations.
    enhanced: bool,
    /// The window size, kept across visualizations.
    size: (usize, usize),
    audio: Vec<f32>,
    /// The frame laid out in a window on the CPU (the fallback and the reference).
    shown: Vec<u32>,
    rgba: Vec<u8>,
    layout: [u32; 12],
    text: Vec<u8>,
    /// Enhanced passes on the GPU, once the page has one.
    gpu: Option<Gpu>,
    /// Smooth motion's step (1: off), kept across visualizations.
    step: f64,
}

/// What runs on the page's GPU.
pub struct Gpu {
    max_binding: u64,
    planner: Planner,
    plan: Plan,
    /// The last frame's script (its writes are read from here) and what it showed.
    script: Script,
    shown: Option<Shown>,
    /// The words for the page.
    enc: Vec<u32>,
    /// Everything the GPU held is to go (a new visualization).
    fresh: bool,
    /// The last frame was recorded.
    scripted: bool,
}

/// The page's names for buffers.
fn res_code(r: Res) -> u32 {
    match r {
        Res::Pic8(i) => i as u32,
        Res::Tmp8 => 2,
        Res::Out8 => 3,
        Res::S1 => 8,
        Res::Acc(i) => 10 + i as u32,
        Res::OutC => 12,
        Res::CPic(i) => 16 + i as u32,
        Res::Map(id) => 0x1000_0000 | id,
    }
}

impl Gpu {
    fn new(max_binding: u64) -> Self {
        Self {
            max_binding,
            planner: Planner::new(max_binding),
            plan: Plan::default(),
            script: Script::default(),
            shown: None,
            enc: Vec::new(),
            fresh: true,
            scripted: false,
        }
    }

    /// The commands as words (addresses are of this module's memory; all valid
    /// until the next render):
    ///
    /// - 1 `res bytes`: a new zeroed buffer (storage, copy source and destination)
    /// - 2 `id address bytes`: a map uploaded (buffer `0x1000_0000 | id`)
    /// - 3 `id`: the map dropped
    /// - 4 `res bytes`: cleared
    /// - 5 `pipe gx gy n` then `n` bindings of three words: `0 res 0` a buffer,
    ///   `1 address bytes` storage made of these bytes, `2 address bytes` a uniform
    ///   buffer of them
    /// - 6 `res stride w h`: the frame to show (rows `stride` bytes apart)
    /// - 7: drop every buffer (before the rest)
    ///
    /// Buffers: 0–1 the 8-bit pictures, 2 their blur's sums, 3 their frame; 8 the
    /// colour blur's rows, 10–11 its sums, 12 the colour frame, 16 on the colour
    /// pictures.
    fn encode(&mut self) {
        let e = &mut self.enc;
        e.clear();
        if std::mem::take(&mut self.fresh) {
            e.push(7);
        }
        let addr = |p: *const u32| p as usize as u32;
        let words = |r: &std::ops::Range<usize>| [addr(self.plan.words[r.start..].as_ptr()), (r.len() * 4) as u32];
        for c in &self.plan.cmds {
            match c {
                Cmd::Alloc { res, bytes } => e.extend([1, res_code(*res), *bytes as u32]),
                Cmd::Upload { id, map } => {
                    e.extend([2, *id, addr(map.as_ptr().cast()), (map.len() * 8) as u32]);
                }
                Cmd::Forget { id } => e.extend([3, *id]),
                Cmd::Clear { res, bytes } => e.extend([4, res_code(*res), *bytes as u32]),
                Cmd::Dispatch { pipe, binds, groups } => {
                    e.extend([5, pipe.index() as u32, groups[0], groups[1], binds.len() as u32]);
                    for b in binds {
                        let w = match b {
                            Bind::Res(r) => [0, res_code(*r), 0],
                            Bind::Words(r) => {
                                let [a, n] = words(r);
                                [1, a, n]
                            }
                            Bind::Uniform(r) => {
                                let [a, n] = words(r);
                                [2, a, n]
                            }
                            Bind::Writes(r) => {
                                let w = &self.script.writes[r.clone()];
                                [1, addr(w.as_ptr().cast()), (w.len() * 8) as u32]
                            }
                            Bind::CWrites(r) => {
                                let w = &self.script.cwrites[r.clone()];
                                [1, addr(w.as_ptr().cast()), (w.len() * 16) as u32]
                            }
                        };
                        e.extend(w);
                    }
                }
            }
        }
        if let Some(sh) = self.shown {
            e.extend([6, res_code(sh.res), sh.stride, sh.size[0], sh.size[1]]);
        }
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Self {
            vis: Kind::Alchemy.create(0, 0),
            live: None,
            enhanced: false,
            size: (384, 288),
            audio: Vec::new(),
            shown: Vec::new(),
            rgba: Vec::new(),
            layout: [0; 12],
            text: Vec::new(),
            gpu: None,
            step: 1.0,
        }
    }

    pub fn set_vis(&mut self, kind: usize, seed: u32, preset: usize) -> bool {
        let Some(&k) = Kind::ALL.get(kind) else { return false };
        self.vis = k.create(seed, preset);
        self.vis.resize(self.size.0, self.size.1);
        self.vis.set_enhanced(self.enhanced);
        self.vis.set_step(self.step);
        if let Some(g) = &mut self.gpu {
            *g = Gpu::new(g.max_binding);
            self.vis.set_recording(true);
        }
        true
    }

    /// Enhanced mode for this and later visualizations; whether this one has it.
    pub fn set_enhanced(&mut self, on: bool) -> bool {
        self.enhanced = on;
        // WMP gave every visualization bins of rate/2048 Hz; enhanced mode uses fixed
        // 21.5 Hz bins (docs/re/enhancements.md), as the desktop app does.
        if let Some(l) = &mut self.live {
            l.variable_freq_step = on;
        }
        self.vis.set_enhanced(on) && on
    }

    pub fn set_audio_format(&mut self, rate: u32, channels: u16) -> bool {
        self.live = LiveAnalyzer::new(rate, channels).ok();
        if let Some(l) = &mut self.live {
            l.variable_freq_step = self.enhanced;
            l.set_fresh(self.step < 1.0);
        }
        self.live.is_some()
    }

    /// Smooth motion: each render advances `step` of the original's frame (1: off),
    /// with the levels of the newest window. It applies in enhanced mode only.
    pub fn set_step(&mut self, step: f64) {
        self.step = if step > 0.0 && step < 1.0 { step } else { 1.0 };
        self.vis.set_step(self.step);
        if let Some(l) = &mut self.live {
            l.set_fresh(self.step < 1.0);
        }
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        self.size = (w.max(1), h.max(1));
        self.vis.resize(self.size.0, self.size.1);
    }

    /// Renders one frame: the analyser's newest frame while playing or paused,
    /// silence when stopped or without audio (like WMP's host).
    pub fn render(&mut self, state: PlayState) {
        let levels = match &mut self.live {
            Some(l) => l.levels(state),
            None => TimedLevel { state, ..TimedLevel::default() },
        };
        self.render_levels(&levels);
    }

    fn render_levels(&mut self, levels: &TimedLevel) {
        self.vis.render(levels);
        self.vis.idle();
        let Some(g) = &mut self.gpu else { return };
        g.plan.clear();
        g.scripted = false;
        if let Some(script) = self.vis.take_script() {
            g.script = script;
            if g.planner.plan(&g.script, &mut g.plan).is_err() {
                // Too large for this GPU: this one draws on the CPU.
                self.vis.set_recording(false);
                g.shown = None;
            } else {
                g.shown = g.planner.colour(&mut g.plan);
                g.scripted = true;
            }
        }
        g.encode();
    }

    /// Where the frame goes in a `ww`×`wh` window: original frames as the original put
    /// them (letterboxed, XP's pick); enhanced ones over the whole window (they are
    /// its size, or made smaller to save time and then scaled up smoothly).
    pub fn layout(&self, ww: usize, wh: usize) -> (Layout, bool) {
        let f = self.vis.frame();
        let (fw, fh) = match self.gpu.as_ref().filter(|g| g.scripted).and_then(|g| g.shown) {
            Some(sh) => (sh.size[0] as usize, sh.size[1] as usize),
            None => (f.width(), f.height()),
        };
        let mut l = Layout::new(fw, fh, ww, wh, None);
        let smooth = self.vis.enhanced() && (fw, fh) != (ww, wh);
        if self.vis.enhanced() {
            l.crop = [0, 0, fw as u32, fh as u32];
            l.rect = [0, 0, ww as u32, wh as u32];
        }
        (l, smooth)
    }

    /// The frame laid out in a `ww`×`wh` window on the CPU, as RGBA.
    pub fn shown_rgba(&mut self, ww: usize, wh: usize) {
        let (l, _) = self.layout(ww, wh);
        self.shown.resize(ww * wh, 0);
        blit(self.vis.frame(), &l, &mut self.shown);
        self.rgba.resize(ww * wh * 4, 0);
        for (o, &p) in self.rgba.as_chunks_mut::<4>().0.iter_mut().zip(&self.shown) {
            *o = [(p >> 16) as u8, (p >> 8) as u8, p as u8, 0xff];
        }
    }

    /// The frame as it is, as RGBA.
    pub fn frame_rgba(&mut self) {
        let f = self.vis.frame();
        self.rgba.resize(f.width() * f.height() * 4, 0);
        f.write_rgba(&mut self.rgba);
    }

    fn set_text(&mut self, s: &str) -> u32 {
        self.text.clear();
        self.text.extend_from_slice(s.as_bytes());
        s.len() as u32
    }
}

/// `s` as a JSON string.
fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            c if (c as u32) < 0x20 => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The session behind a handle from [`wmpvis_new`].
///
/// # Safety
/// `h` must come from [`wmpvis_new`].
unsafe fn session<'a>(h: *mut Session) -> &'a mut Session {
    unsafe { &mut *h }
}

#[unsafe(no_mangle)]
pub extern "C" fn wmpvis_new() -> *mut Session {
    Box::into_raw(Box::new(Session::new()))
}

/// The number of visualizations `wmpvis_set_vis` takes (indices from 0).
#[unsafe(no_mangle)]
pub extern "C" fn wmpvis_kind_count() -> u32 {
    Kind::ALL.len() as u32
}

/// # Safety
/// `h` must come from [`wmpvis_new`] (as for every function taking one).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_text_ptr(h: *mut Session) -> *const u8 {
    unsafe { session(h) }.text.as_ptr()
}

/// The title of visualization `kind`, as text.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_kind_title(h: *mut Session, kind: u32) -> u32 {
    let s = unsafe { session(h) };
    s.set_text(Kind::ALL.get(kind as usize).map_or("", |k| k.title()))
}

/// The short id of visualization `kind` (`alchemy`, `bars`, …), as text.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_kind_id(h: *mut Session, kind: u32) -> u32 {
    let s = unsafe { session(h) };
    s.set_text(Kind::ALL.get(kind as usize).map_or("", |k| k.id()))
}

/// Switches to visualization `kind` with `rand()` seeded by `seed`, on `preset`.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_set_vis(h: *mut Session, kind: u32, seed: u32, preset: u32) -> bool {
    unsafe { session(h) }.set_vis(kind as usize, seed, preset as usize)
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_set_enhanced(h: *mut Session, on: bool) -> bool {
    unsafe { session(h) }.set_enhanced(on)
}

/// Smooth motion (enhanced mode only): each render advances `step` (0 < step < 1)
/// of the original's frame (1/30 s), the levels from the newest window; 1 is off.
/// The page renders at the display's rate with `step` = 30 / that rate.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_set_step(h: *mut Session, step: f64) {
    unsafe { session(h) }.set_step(step)
}

/// The size of the canvas in device pixels.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_resize(h: *mut Session, width: u32, height: u32) {
    unsafe { session(h) }.resize(width as usize, height as usize)
}

/// Room for `n` bytes of text going in (UTF-8), for the calls that read it.
///
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_text_in(h: *mut Session, n: u32) -> *mut u8 {
    let s = unsafe { session(h) };
    s.text.resize(n as usize, 0);
    s.text.as_mut_ptr()
}

/// The visualization's parameters with their values, as JSON (text): an array of
/// `{id, label, group, kind, value}`, `kind` one of `float` (with `min`, `max`),
/// `int` (`min`, `max`), `bool`, `color` (value a `COLORREF`) or `choice` (with
/// `names`, value an index).
///
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_params(h: *mut Session) -> u32 {
    let s = unsafe { session(h) };
    let mut out = String::from("[");
    for (i, p) in s.vis.params().iter().enumerate() {
        let kind = match &p.kind {
            params::Kind::Float { min, max } => format!("\"float\",\"min\":{min},\"max\":{max}"),
            params::Kind::Int { min, max } => format!("\"int\",\"min\":{min},\"max\":{max}"),
            params::Kind::Bool => "\"bool\"".into(),
            params::Kind::Color => "\"color\"".into(),
            params::Kind::Choice(names) => {
                let names: Vec<String> = names.iter().map(|n| json_str(n)).collect();
                format!("\"choice\",\"names\":[{}]", names.join(","))
            }
        };
        let value = s.vis.param(i).filter(|v| v.is_finite()).unwrap_or(0.0);
        if i > 0 {
            out.push(',');
        }
        out += &format!(
            "{{\"id\":{},\"label\":{},\"group\":{},\"kind\":{kind},\"value\":{value}}}",
            json_str(&p.id),
            json_str(&p.label),
            json_str(&p.group)
        );
    }
    out.push(']');
    s.set_text(&out)
}

/// Sets parameter `i` of [`wmpvis_params`]'s list.
///
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_set_param(h: *mut Session, i: u32, value: f64) -> bool {
    let s = unsafe { session(h) };
    s.vis.set_param(i as usize, value)
}

/// The parameters' values as text (`id=value` lines).
///
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_params_save(h: *mut Session) -> u32 {
    let s = unsafe { session(h) };
    let text = params::save(s.vis.as_ref());
    s.set_text(&text)
}

/// Sets the values in the `n` bytes written to [`wmpvis_text_in`], as
/// [`wmpvis_params_save`] wrote them; returns how many were set.
///
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_params_load(h: *mut Session, n: u32) -> u32 {
    let s = unsafe { session(h) };
    let text = String::from_utf8_lossy(&s.text[..(n as usize).min(s.text.len())]).into_owned();
    params::load(s.vis.as_mut(), &text) as u32
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_preset_count(h: *mut Session) -> u32 {
    unsafe { session(h) }.vis.preset_names().len() as u32
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_preset_name(h: *mut Session, i: u32) -> u32 {
    let s = unsafe { session(h) };
    let name = s.vis.preset_names().get(i as usize).copied().unwrap_or("");
    s.set_text(name)
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_current_preset(h: *mut Session) -> u32 {
    unsafe { session(h) }.vis.current_preset() as u32
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_select_preset(h: *mut Session, i: u32) -> bool {
    unsafe { session(h) }.vis.select_preset(i as usize)
}

/// The render sizes on offer (Battery's), 0 if there is no choice.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_resolution_count(h: *mut Session) -> u32 {
    unsafe { session(h) }.vis.resolutions().len() as u32
}

/// Render size `i` as text, `W×H`.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_resolution_name(h: *mut Session, i: u32) -> u32 {
    let s = unsafe { session(h) };
    let name = s.vis.resolutions().get(i as usize).map(|(w, h)| format!("{w}×{h}")).unwrap_or_default();
    s.set_text(&name)
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_resolution(h: *mut Session) -> u32 {
    unsafe { session(h) }.vis.resolution() as u32
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_set_resolution(h: *mut Session, i: u32) -> bool {
    unsafe { session(h) }.vis.set_resolution(i as usize)
}

/// The audio's sample rate and channel count (1 or 2); false if WMP's analysis
/// cannot take them.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_set_audio_format(h: *mut Session, rate: u32, channels: u32) -> bool {
    unsafe { session(h) }.set_audio_format(rate, channels as u16)
}

/// Room for `n` interleaved f32 samples, to fill before [`wmpvis_push_audio`].
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_audio_ptr(h: *mut Session, n: u32) -> *mut f32 {
    let s = unsafe { session(h) };
    s.audio.resize(n as usize, 0.0);
    s.audio.as_mut_ptr()
}

/// Feeds the first `n` samples at [`wmpvis_audio_ptr`] to the analysis.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_push_audio(h: *mut Session, n: u32) {
    let s = unsafe { session(h) };
    let n = (n as usize).min(s.audio.len());
    if let Some(l) = &mut s.live {
        l.push(&s.audio[..n]);
    }
}

/// Renders a frame. `state` is a `PlayState`: 0 stopped, 1 paused, 2 playing.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_render(h: *mut Session, state: u32) {
    let state = match state {
        2 => PlayState::Playing,
        1 => PlayState::Paused,
        _ => PlayState::Stopped,
    };
    unsafe { session(h) }.render(state)
}

/// The visualization's title, with its preset, as text.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_title(h: *mut Session) -> u32 {
    let s = unsafe { session(h) };
    let t = s.vis.title().to_owned();
    s.set_text(&t)
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_enhanced(h: *mut Session) -> bool {
    unsafe { session(h) }.vis.enhanced()
}

/// The last frame's own pixels: `wmpvis_frame_width` × `wmpvis_frame_height`
/// little-endian `0x00RRGGBB`, i.e. bytes B G R X. Valid until the next render.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_pixels_ptr(h: *mut Session) -> *const u32 {
    unsafe { session(h) }.vis.frame().pixels().as_ptr()
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_frame_width(h: *mut Session) -> u32 {
    unsafe { session(h) }.vis.frame().width() as u32
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_frame_height(h: *mut Session) -> u32 {
    unsafe { session(h) }.vis.frame().height() as u32
}

/// Where the last frame goes in a `width`×`height` canvas, for the page's shader:
/// 12 u32 at the returned pointer: crop (left, top, width, height) in the frame, the
/// rectangle (x, y, width, height) it fills in the canvas (black around it), frame
/// width and height, and 1 if it is to be scaled smoothly (an enhanced frame
/// rendered smaller), else 0 (XP's `StretchBlt` pick); then 0.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_layout(h: *mut Session, width: u32, height: u32) -> *const u32 {
    let s = unsafe { session(h) };
    let (l, smooth) = s.layout(width as usize, height as usize);
    s.layout = [
        l.crop[0],
        l.crop[1],
        l.crop[2],
        l.crop[3],
        l.rect[0],
        l.rect[1],
        l.rect[2],
        l.rect[3],
        l.src[0],
        l.src[1],
        smooth as u32,
        0,
    ];
    s.layout.as_ptr()
}

/// The last frame laid out in a `width`×`height` canvas on the CPU, as RGBA: what
/// the page's shader draws, without WebGL2 (smooth scaling aside: a frame to be
/// scaled smoothly is picked as XP did it here). Valid until the next call.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_shown_rgba(h: *mut Session, width: u32, height: u32) -> *const u8 {
    let s = unsafe { session(h) };
    s.shown_rgba(width as usize, height as usize);
    s.rgba.as_ptr()
}

/// The last frame as it is, as RGBA (`wmpvis_frame_width` × `wmpvis_frame_height`).
/// Valid until the next call.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_frame_rgba(h: *mut Session) -> *const u8 {
    let s = unsafe { session(h) };
    s.frame_rgba();
    s.rgba.as_ptr()
}

/// Enhanced passes on the page's GPU from now on (`max_binding`: the largest
/// storage binding it takes, in bytes).
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_gpu_start(h: *mut Session, max_binding: u32) {
    let s = unsafe { session(h) };
    s.gpu = Some(Gpu::new(max_binding as u64));
    s.vis.set_recording(true);
}

/// The last render's commands for the GPU (see [`Gpu::encode`]): their number of
/// words, at `wmpvis_gpu_plan_ptr`. Without a frame to show from them (none, the
/// 6), the page shows the CPU's.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_gpu_plan(h: *mut Session) -> u32 {
    unsafe { session(h) }.gpu.as_ref().map_or(0, |g| g.enc.len() as u32)
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_gpu_plan_ptr(h: *mut Session) -> *const u32 {
    unsafe { session(h) }.gpu.as_ref().map_or(std::ptr::null(), |g| g.enc.as_ptr())
}

/// The number of compute pipelines (`wmpvis_shader` 0 to this − 1; this one is the
/// presenting render pipeline's).
#[unsafe(no_mangle)]
pub extern "C" fn wmpvis_pipe_count() -> u32 {
    Pipe::ALL.len() as u32
}

/// Shader `i`'s WGSL, as text.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_shader(h: *mut Session, i: u32) -> u32 {
    let s = unsafe { session(h) };
    let src = match Pipe::ALL.get(i as usize) {
        Some(p) => p.source(),
        None => wmpvis_core::plan::PRESENT.to_string(),
    };
    s.set_text(&src)
}

/// Renders frame `i` of the synthetic signal (`synth::levels`), playing.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_render_synth(h: *mut Session, i: u32) {
    use std::cell::RefCell;
    thread_local!(static LEVELS: RefCell<Vec<TimedLevel>> = const { RefCell::new(Vec::new()) });
    let levels = LEVELS.with_borrow_mut(|l| {
        if l.len() <= i as usize {
            *l = wmpvis_core::synth::levels((i as usize + 1).max(64));
        }
        l[i as usize].clone()
    });
    unsafe { session(h) }.render_levels(&levels);
}

/// Frees a session.
/// # Safety
/// As for [`wmpvis_text_ptr`]; `h` is not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_free(h: *mut Session) {
    drop(unsafe { Box::from_raw(h) });
}

/// Starts the threaded build's helper threads, so that work is spread over `n`
/// threads (the first call counts); returns how many helpers there are (0 in the
/// single-threaded build).
#[unsafe(no_mangle)]
pub extern "C" fn wmpvis_threads_start(n: u32) -> u32 {
    wmpvis_core::par::start(n as usize) as u32
}

/// How many threads the CPU's work is spread over.
#[unsafe(no_mangle)]
pub extern "C" fn wmpvis_threads() -> u32 {
    wmpvis_core::par::threads() as u32
}

/// A helper thread's worker trapped: work waiting for it panics instead of
/// waiting forever.
#[unsafe(no_mangle)]
pub extern "C" fn wmpvis_thread_failed() {
    wmpvis_core::par::helper_failed()
}

/// The threaded build's allocations, behind a lock that spins: the C runtime's
/// `malloc` sleeps when two threads want it at once, and a wait traps on the
/// browser's main thread. Behind this lock it is never contended.
#[cfg(wmpvis_threads)]
mod spin_alloc {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct SpinAlloc(AtomicBool);

    #[global_allocator]
    static ALLOC: SpinAlloc = SpinAlloc(AtomicBool::new(false));

    impl SpinAlloc {
        fn locked<R>(&self, f: impl FnOnce() -> R) -> R {
            while self.0.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
                std::hint::spin_loop();
            }
            let r = f();
            self.0.store(false, Ordering::Release);
            r
        }
    }

    // SAFETY: each call is System's, one at a time.
    unsafe impl GlobalAlloc for SpinAlloc {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            self.locked(|| unsafe { System.alloc(l) })
        }
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            self.locked(|| unsafe { System.alloc_zeroed(l) })
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            self.locked(|| unsafe { System.dealloc(p, l) })
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
            self.locked(|| unsafe { System.realloc(p, l, n) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every visualization runs through the session, before and after a resize and
    /// with enhanced mode on, fed by the analysis.
    #[test]
    fn every_visualization_renders() {
        let mut s = Session::new();
        assert!(s.set_audio_format(48_000, 2));
        let tone: Vec<f32> = (0..48_000 * 2).map(|i| (i as f32 * 0.03).sin() * 0.5).collect();
        for k in 0..Kind::ALL.len() {
            assert!(s.set_vis(k, 7, 0));
            for (i, enhanced) in [false, true].into_iter().enumerate() {
                s.set_enhanced(enhanced);
                s.resize(320 + 40 * i, 200);
                for c in tone.chunks(1600).take(10) {
                    s.live.as_mut().unwrap().push(c);
                    s.render(PlayState::Playing);
                }
                let (l, _) = s.layout(320 + 40 * i, 200);
                let [_, _, w, h] = l.rect;
                // Fixed-size original frames are stretched to the window's width or height.
                assert!(w == 320 + 40 * i as u32 || h == 200, "{w}x{h}");
                s.shown_rgba(320 + 40 * i, 200);
                assert_eq!(s.rgba.len(), (320 + 40 * i) * 200 * 4);
            }
        }
    }

    /// With the GPU on, enhanced visualizations encode well-formed plans that show
    /// a frame of the window's size; the others encode nothing to show.
    #[test]
    fn gpu_plans_are_well_formed() {
        for (k, kind) in Kind::ALL.iter().enumerate() {
            let mut s = Session::new();
            s.resize(203, 117);
            s.set_enhanced(true);
            s.gpu = Some(Gpu::new(1 << 30));
            assert!(s.set_vis(k, 7, 0));
            let mut shown = 0;
            for f in 0..30 {
                s.render_levels(&wmpvis_core::synth::levels(30)[f]);
                let e = &s.gpu.as_ref().unwrap().enc;
                let mut i = 0;
                while i < e.len() {
                    i += match e[i] {
                        1 | 4 => 3,
                        2 => 4,
                        3 => 2,
                        5 => {
                            assert!((e[i + 1] as usize) < Pipe::ALL.len());
                            assert!(e[i + 2] > 0 && e[i + 3] > 0);
                            5 + 3 * e[i + 4] as usize
                        }
                        6 => {
                            assert_eq!(e[i + 3..i + 5], [203, 117]);
                            shown += 1;
                            5
                        }
                        7 => 1,
                        c => panic!("command {c} at {i}"),
                    };
                }
                assert_eq!(i, e.len());
            }
            let gpu = matches!(kind, Kind::Battery | Kind::Ambience | Kind::Plenoptic | Kind::Alchemy);
            // (Alchemy makes its enhanced canvas in its first render: that one is the CPU's.)
            assert!(if gpu { shown >= 29 } else { shown == 0 }, "{kind:?}: {shown}");
        }
    }
}
