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
//! 3. each frame: `wmpvis_render(h, state)`, then read
//!    `wmpvis_frame_width(h) * wmpvis_frame_height(h) * 4` RGBA bytes from
//!    `wmpvis_frame_ptr(h)`
//!
//! Text (titles, preset names) is returned as a length, the UTF-8 bytes at
//! `wmpvis_text_ptr(h)`. Any call may grow the memory: views of it must be made
//! afresh after each.

use wmpvis_core::catalog::Kind;
use wmpvis_core::live::LiveAnalyzer;
use wmpvis_core::{PlayState, Surface, TimedLevel, Visualization, gdi};

pub struct Session {
    vis: Box<dyn Visualization>,
    live: Option<LiveAnalyzer>,
    /// Enhanced mode, kept across visualizations.
    enhanced: bool,
    /// The window size, kept across visualizations.
    size: (usize, usize),
    audio: Vec<f32>,
    /// The frame as shown: original-mode frames of a fixed size stretched (as XP's
    /// StretchBlt) to the largest rectangle of their shape in the window.
    shown: Surface,
    shown_size: (usize, usize),
    rgba: Vec<u8>,
    text: Vec<u8>,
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
            shown: Surface::new(1, 1),
            shown_size: (384, 288),
            rgba: Vec::new(),
            text: Vec::new(),
        }
    }

    pub fn set_vis(&mut self, kind: usize, seed: u32, preset: usize) -> bool {
        let Some(&k) = Kind::ALL.get(kind) else { return false };
        self.vis = k.create(seed, preset);
        self.vis.resize(self.size.0, self.size.1);
        self.vis.set_enhanced(self.enhanced);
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
        }
        self.live.is_some()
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
        self.vis.render(&levels);
        self.vis.idle();
        let f = self.vis.frame();
        let (fw, fh) = (f.width(), f.height());
        let (ww, wh) = self.size;
        // Enhanced frames are drawn for the window (the page scales them if they were
        // made smaller); original ones of another size are stretched here as WMP did.
        let (dw, dh) = if self.vis.enhanced() || (fw, fh) == (ww, wh) {
            (fw, fh)
        } else if ww * fh <= wh * fw {
            (ww, (ww * fh / fw).max(1))
        } else {
            ((wh * fw / fh).max(1), wh)
        };
        self.shown_size = (dw, dh);
        self.rgba.resize(dw * dh * 4, 0);
        if (dw, dh) == (fw, fh) {
            f.write_rgba(&mut self.rgba);
        } else {
            if (self.shown.width(), self.shown.height()) != (dw, dh) {
                self.shown = Surface::new(dw, dh);
            }
            gdi::stretch_blt(f, [0, 0, fw, fh], self.shown.pixels_mut(), dw, dh);
            self.shown.write_rgba(&mut self.rgba);
        }
    }

    fn set_text(&mut self, s: &str) -> u32 {
        self.text.clear();
        self.text.extend_from_slice(s.as_bytes());
        s.len() as u32
    }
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

/// The size of the canvas in device pixels.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_resize(h: *mut Session, width: u32, height: u32) {
    unsafe { session(h) }.resize(width as usize, height as usize)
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

/// The last frame as RGBA. Valid until the next call.
/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_frame_ptr(h: *mut Session) -> *const u8 {
    unsafe { session(h) }.rgba.as_ptr()
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_frame_width(h: *mut Session) -> u32 {
    unsafe { session(h) }.shown_size.0 as u32
}

/// # Safety
/// As for [`wmpvis_text_ptr`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_frame_height(h: *mut Session) -> u32 {
    unsafe { session(h) }.shown_size.1 as u32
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
                let (w, h) = s.shown_size;
                assert_eq!(s.rgba.len(), w * h * 4);
                // Fixed-size original frames are stretched to the window's width or height.
                assert!(w == 320 + 40 * i || h == 200, "{w}x{h}");
            }
        }
    }
}
