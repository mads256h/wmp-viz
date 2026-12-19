//! The effect registry. Every effect is a placeholder until it is reverse
//! engineered: placeholders keep the right base parameters (so scheduling is
//! already exact) but draw nothing and consume no `rand()` values.

use super::effect::{Effect, EffectBase, kind};
use crate::Rand;

/// Base parameters of one registered effect, in `AddEffects` order (0x4b0db836).
#[derive(Clone, Copy, Debug)]
pub struct EffectSpec {
    pub class_name: &'static str,
    pub display_name: &'static str,
    pub weight: f32,
    pub kind: i32,
    pub name_id: u32,
    pub has_mmx: bool,
    pub timer_id: u32,
}

#[rustfmt::skip]
pub const REGISTRY: [EffectSpec; 7] = [
    EffectSpec { class_name: "CToleranceShift", display_name: "Shift", weight: 1.0, kind: kind::SHIFT, name_id: 103, has_mmx: false, timer_id: 9 },
    EffectSpec { class_name: "CToleranceBlur", display_name: "Blur", weight: 1.0, kind: kind::BLUR, name_id: 101, has_mmx: true, timer_id: 7 },
    EffectSpec { class_name: "CToleranceBlurSwitch", display_name: "SwitchBlur", weight: 0.2, kind: kind::BLUR, name_id: 102, has_mmx: false, timer_id: 8 },
    EffectSpec { class_name: "CTRenderWonderWave", display_name: "WonderWave", weight: 1.0, kind: kind::FOREGROUND, name_id: 108, has_mmx: false, timer_id: 13 },
    EffectSpec { class_name: "CTRenderSuperStar", display_name: "SuperStar", weight: 0.5, kind: kind::FOREGROUND, name_id: 107, has_mmx: false, timer_id: 12 },
    EffectSpec { class_name: "CTRenderBassBounce", display_name: "Bass Bounce", weight: 0.5, kind: kind::BASS, name_id: 115, has_mmx: false, timer_id: 6 },
    EffectSpec { class_name: "CTStrongRenderAtomBalls", display_name: "AtomBalls", weight: 0.9, kind: kind::FOREGROUND, name_id: 113, has_mmx: false, timer_id: 17 },
];

impl EffectSpec {
    pub fn base(&self) -> EffectBase {
        let mut b = EffectBase::new(self.class_name);
        b.weight = self.weight;
        b.kind = self.kind;
        b.name_id = self.name_id;
        b.has_mmx = self.has_mmx;
        b.timer_id = self.timer_id;
        b
    }
}

/// An effect that hasn't been ported yet.
pub struct Placeholder {
    base: EffectBase,
}

impl Placeholder {
    pub fn new(spec: &EffectSpec) -> Self {
        Self { base: spec.base() }
    }
}

impl Effect for Placeholder {
    fn base(&self) -> &EffectBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut EffectBase {
        &mut self.base
    }
}

/// Builds the effects in registry order. Effect constructors call `rand()` (the
/// originals do, before `srand`), so construction order matters.
pub fn standard_effects(rng: &mut dyn Rand) -> Vec<Box<dyn Effect>> {
    REGISTRY
        .iter()
        .map(|s| match s.class_name {
            "CToleranceShift" => Box::new(super::shift::Shift::new(s, rng)) as Box<dyn Effect>,
            "CTRenderWonderWave" => Box::new(super::wonderwave::WonderWave::new(s, rng)),
            "CTRenderSuperStar" => Box::new(super::superstar::SuperStar::new(s, rng)),
            "CTStrongRenderAtomBalls" => Box::new(super::atomballs::AtomBalls::new(s, rng)),
            "CTRenderBassBounce" => Box::new(super::bassbounce::BassBounce::new(s)),
            _ => Box::new(Placeholder::new(s)) as Box<dyn Effect>,
        })
        .collect()
}
