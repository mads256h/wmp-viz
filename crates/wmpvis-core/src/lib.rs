//! Pixel-exact reimplementation of the Windows Media Player 9 visualizations.
//!
//! Everything here is deterministic and platform independent: given the same
//! [`TimedLevel`] stream and seed, a visualization produces the same pixels as
//! the original DLL running under the reference harness (`harness/`).
//!
//! Floating point: the originals run on x87 with precision control set to 53 bits
//! (control word `0x027F`), so `double` arithmetic is modelled as `f64` and `float`
//! constants as `f32 as f64`. Transcendentals (`sin`, `cos`, `pow`, …) are a known
//! risk, because msvcrt evaluates them with x87 instructions; each one gets
//! checked against the reference as the effects are ported.

pub mod alchemy;
pub mod audio;
pub mod catalog;
pub mod debug;
pub mod gdi;
pub mod live;
pub mod pace;
pub mod par;
pub mod params;
pub mod plan;
pub mod present;
pub mod profile;
pub mod raster;
pub mod record;
pub mod rng;
pub mod sa;
pub mod surface;
pub mod synth;
pub mod wmp;
pub mod x87;

pub use audio::{PlayState, TimedLevel};
pub use rng::{MsvcRand, Rand};
pub use surface::Surface;

/// A visualization, mirroring the parts of `IWMPEffects` that affect pixels.
pub trait Visualization {
    /// Display name (the original's `GetTitle`).
    fn title(&self) -> &str;
    /// Renders one frame. Like the originals, nothing happens unless
    /// `levels.state` is [`PlayState::Playing`]: the previous frame stays.
    fn render(&mut self, levels: &TimedLevel);
    /// The image to display. Its size is the visualization's internal resolution,
    /// which the host scales to the window.
    fn frame(&self) -> &Surface;
    /// The part of [`frame`](Self::frame) to show instead of all of it, as
    /// (left, top, right, bottom). Only Alchemy's BassBounce sets one, and the
    /// original never used it, so hosts show it only as an enhancement.
    fn zoom_rect(&self) -> Option<[i32; 4]> {
        None
    }
    /// The size of the window the host draws into, in pixels. wmp.dll's GDI
    /// visualizations draw at that size (the RECT `Render` gets); the others
    /// render at a fixed resolution and ignore it.
    fn resize(&mut self, _width: usize, _height: usize) {}
    /// `GetPresetTitle` for each preset; empty if there are none.
    fn preset_names(&self) -> &[&'static str] {
        &[]
    }
    /// `GetCurrentPreset`.
    fn current_preset(&self) -> usize {
        0
    }
    /// `SetCurrentPreset`; false if `index` is out of range.
    fn select_preset(&mut self, _index: usize) -> bool {
        false
    }
    /// Enhanced mode: the visualization draws at the size it is given by
    /// [`resize`](Self::resize) (the window's, in physical pixels), with everything
    /// sized as it looked at the original's resolution, and with the fixes listed in
    /// `docs/re/enhancements.md` for it. Off (the default) is the original, pixel for
    /// pixel. Returns false, changing nothing, if the visualization has no enhanced
    /// mode yet.
    fn set_enhanced(&mut self, _on: bool) -> bool {
        false
    }
    /// Whether enhanced mode is on.
    fn enhanced(&self) -> bool {
        false
    }
    /// The fixed render sizes the visualization offers (Battery's options page);
    /// empty if it has no choice.
    fn resolutions(&self) -> &[(i32, i32)] {
        &[]
    }
    /// The index into `resolutions` in use.
    fn resolution(&self) -> usize {
        0
    }
    /// Switch to `resolutions()[index]`; false if out of range.
    fn set_resolution(&mut self, _index: usize) -> bool {
        false
    }
    /// Spare-time work that never changes the output, such as building data a
    /// later preset switch would otherwise compute all at once. Hosts call it after
    /// each frame; one call does about a millisecond of work.
    fn idle(&mut self) {}
    /// Smooth motion ([`pace`]): each render advances `step` (0 < step ≤ 1) of the
    /// original's frame (1/30 s) instead of a whole one, so a host can render at the
    /// display's rate without anything moving faster. It applies only in enhanced
    /// mode; the original always steps whole frames. While it applies, a render
    /// steps even when the levels' time stamp has not changed (hosts pass
    /// [`PlayState::Paused`] when no audio arrives). Hosts call it when their rate
    /// changes, which should be rare: some visualizations rebuild tables for a step.
    /// Returns false, changing nothing, if the visualization cannot.
    fn set_step(&mut self, _step: f64) -> bool {
        false
    }
    /// Enhanced mode on the GPU (see [`record`]): with `on`, enhanced renders record
    /// a [`record::Script`] instead of drawing, and [`frame`](Self::frame) is not
    /// kept up to date while they do. Starting or stopping clears the picture.
    /// Returns false, changing nothing, if the visualization cannot.
    fn set_recording(&mut self, _on: bool) -> bool {
        false
    }
    /// What the renders since the last call recorded; `None` while they draw on the
    /// CPU (recording off, or not in enhanced mode).
    fn take_script(&mut self) -> Option<record::Script> {
        None
    }
    /// The parameters a panel can edit (see [`params`]); empty if none. The list
    /// can change after [`set_param`](Self::set_param) or a preset change.
    fn params(&self) -> Vec<params::Param> {
        Vec::new()
    }
    /// The value of parameter `index` of [`params`](Self::params).
    fn param(&self, _index: usize) -> Option<f64> {
        None
    }
    /// Sets parameter `index` (the value as [`params::Param::clamp`] leaves it);
    /// it takes effect from the next render. Returns false, changing nothing, if
    /// there is no such parameter.
    fn set_param(&mut self, _index: usize, _value: f64) -> bool {
        false
    }
}
