//! WebAssembly interface. Deliberately a plain C ABI over linear memory, so the
//! JS side (`web/main.js`) needs no generated glue:
//!
//! 1. `h = wmpvis_create(kind, seed)`
//! 2. each frame: write 4096 bytes (`frequency[2][1024]`, `waveform[2][1024]`) to
//!    `wmpvis_levels_ptr(h)`, call `wmpvis_render(h, state)`, then read
//!    `wmpvis_frame_width(h) * wmpvis_frame_height(h) * 4` RGBA bytes from
//!    `wmpvis_frame_ptr(h)`
//! 3. `wmpvis_destroy(h)`

use wmpvis_core::alchemy::Alchemy;
use wmpvis_core::debug::Scope;
use wmpvis_core::{PlayState, TimedLevel, Visualization};

/// Visualization ids accepted by [`wmpvis_create`].
pub const KIND_ALCHEMY: u32 = 0;
pub const KIND_DEBUG_SCOPE: u32 = 100;

pub struct Instance {
    vis: Box<dyn Visualization>,
    levels_raw: Box<[u8; TimedLevel::RAW_LEN]>,
    levels: TimedLevel,
    rgba: Vec<u8>,
}

impl Instance {
    pub fn new(kind: u32, seed: u32) -> Option<Self> {
        let vis: Box<dyn Visualization> = match kind {
            KIND_ALCHEMY => Box::new(Alchemy::new(seed)),
            KIND_DEBUG_SCOPE => Box::new(Scope::new(384, 288)),
            _ => return None,
        };
        let mut levels_raw = Box::new([0u8; TimedLevel::RAW_LEN]);
        levels_raw[2048..].fill(128);
        let f = vis.frame();
        let rgba = vec![0; f.width() * f.height() * 4];
        Some(Self { vis, levels_raw, levels: TimedLevel::default(), rgba })
    }

    pub fn render(&mut self, state: PlayState) {
        self.levels = TimedLevel::from_raw(&self.levels_raw[..], state, 0);
        self.vis.render(&self.levels);
        let f = self.vis.frame();
        self.rgba.resize(f.width() * f.height() * 4, 0);
        f.write_rgba(&mut self.rgba);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn wmpvis_create(kind: u32, seed: u32) -> *mut Instance {
    Instance::new(kind, seed).map_or(core::ptr::null_mut(), |i| Box::into_raw(Box::new(i)))
}

/// # Safety
/// `h` must come from [`wmpvis_create`] and not have been destroyed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_destroy(h: *mut Instance) {
    if !h.is_null() {
        drop(unsafe { Box::from_raw(h) });
    }
}

/// # Safety
/// As for [`wmpvis_destroy`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_levels_ptr(h: *mut Instance) -> *mut u8 {
    unsafe { (*h).levels_raw.as_mut_ptr() }
}

/// Renders a frame. `state` is a `PlayState` (2 = playing).
/// # Safety
/// As for [`wmpvis_destroy`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_render(h: *mut Instance, state: u32) {
    let state = match state {
        2 => PlayState::Playing,
        1 => PlayState::Paused,
        _ => PlayState::Stopped,
    };
    unsafe { (*h).render(state) }
}

/// # Safety
/// As for [`wmpvis_destroy`]. The pointer is valid until the next call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_frame_ptr(h: *mut Instance) -> *const u8 {
    unsafe { (*h).rgba.as_ptr() }
}

/// # Safety
/// As for [`wmpvis_destroy`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_frame_width(h: *mut Instance) -> u32 {
    unsafe { (*h).vis.frame().width() as u32 }
}

/// # Safety
/// As for [`wmpvis_destroy`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wmpvis_frame_height(h: *mut Instance) -> u32 {
    unsafe { (*h).vis.frame().height() as u32 }
}
