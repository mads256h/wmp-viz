//! `CToleranceRenderEffect`: the effect base class. See `docs/re/alchemy-core.md` §7.

use super::render_data::RenderData;
use crate::Rand;

/// Effect categories (`+0x44`). Render steps pick effects of one type.
pub mod kind {
    /// Blur and SwitchBlur. No render step of the shipped cycle uses it.
    pub const BLUR: i32 = 2;
    pub const SHIFT: i32 = 3;
    pub const FOREGROUND: i32 = 4;
    /// The base class default. Used by render steps, but no shipped effect has it.
    pub const UNUSED_5: i32 = 5;
    pub const UNUSED_6: i32 = 6;
    pub const BASS: i32 = 7;
}

/// Fade state (`+0x28`), driven by `CToleranceRenderStep::Render`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fade {
    Steady = 0,
    In = 1,
    Out = 2,
}

/// The base class's fields.
#[derive(Clone, Debug)]
pub struct EffectBase {
    pub width: i32,
    pub height: i32,
    pub half_width: i32,
    pub half_height: i32,
    /// Half the diagonal: `sqrt(w*w + h*h) * 0.5`.
    pub half_diagonal: f64,
    /// Chance of being picked when a step selects effects (`float` in the original).
    pub weight: f32,
    pub selected: bool,
    pub fade: Fade,
    pub fade_counter: i32,
    pub fade_length: i32,
    /// String table id of the display name.
    pub name_id: u32,
    /// Class name in mpvis.pdb, used to line effects up with reference traces.
    pub class_name: &'static str,
    pub has_mmx: bool,
    /// Profiling timer id (index into the original's timer name table).
    pub timer_id: u32,
    pub kind: i32,
}

impl EffectBase {
    pub fn new(class_name: &'static str) -> Self {
        Self {
            width: 0,
            height: 0,
            half_width: 0,
            half_height: 0,
            half_diagonal: 0.0,
            weight: 1.0,
            selected: false,
            fade: Fade::Steady,
            fade_counter: 1,
            fade_length: 1,
            name_id: 0,
            class_name,
            has_mmx: false,
            timer_id: 6,
            kind: kind::UNUSED_5,
        }
    }
}

/// The effect vtable. Default methods are the base class's.
pub trait Effect {
    fn base(&self) -> &EffectBase;
    fn base_mut(&mut self) -> &mut EffectBase;

    /// Vtable slot 8, called by [`set_size`] after the base fields are updated.
    fn size_change(&mut self, _rng: &mut dyn Rand) {}
    /// Slot 5: pick new random parameters (called when a step selects the effect).
    fn randomize(&mut self, _rng: &mut dyn Rand) {}
    /// Slot 4: like `randomize` but more drastic. The base calls `randomize`.
    fn force_randomize(&mut self, _arg: i32, rng: &mut dyn Rand) {
        self.randomize(rng)
    }
    /// Slot 6: used instead of `normal_render` when `has_mmx` and the CPU has MMX.
    /// The base is a no-op (it shares a folded stub with `normal_render`).
    fn mmx_render(&mut self, _rd: &mut RenderData, _rng: &mut dyn Rand) {}
    /// Slot 7. The base is a no-op.
    fn normal_render(&mut self, _rd: &mut RenderData, _rng: &mut dyn Rand) {}
}

/// `CToleranceRenderEffect::SetSize` (vtable slot 3).
pub fn set_size(e: &mut dyn Effect, width: i32, height: i32, rng: &mut dyn Rand) {
    let b = e.base_mut();
    b.width = width;
    b.height = height;
    b.half_width = width >> 1;
    b.half_height = height >> 1;
    b.half_diagonal = ((width * width + height * height) as f64).sqrt() * 0.5;
    e.size_change(rng);
}
