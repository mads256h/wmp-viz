//! `CTRenderBassBounce`: zooms the picture in on strong beats by writing a
//! centred rectangle to `RenderData::zoom_rect`. It draws nothing, and WMP9 never
//! uses the rectangle, so it is invisible there. It still has to be modelled:
//! the scheduler picks it and its Randomize calls `rand()`.
//! See `docs/re/alchemy-bassbounce.md`.

use super::effect::{Effect, EffectBase, Fade};
use super::effects::EffectSpec;
use super::random::{rand_double, rand_long, safe_mod};
use super::render_data::RenderData;
use crate::Rand;
use crate::x87::{fsin, ftol};

pub struct BassBounce {
    base: EffectBase,
    /// `+0x48` "BassJump": the scale a strong beat jumps to.
    pub jump: f64,
    /// `+0x50` "Hover": depth of the idle sine wobble.
    pub hover: f64,
    /// `+0x58` "BounceFrame": period of the wobble, in frames (40).
    pub period: i32,
    /// `+0x5c`: the part of the picture shown, 1 = all of it.
    pub scale: f32,
    /// `+0x60`: frames since the last strong beat.
    pub frame: i32,
}

impl BassBounce {
    /// `CTRenderBassBounce::CTRenderBassBounce` (0x4b0e0cd9): no `rand()`.
    pub fn new(spec: &EffectSpec) -> Self {
        Self { base: spec.base(), jump: 0.0, hover: 0.0, period: 40, scale: 1.0, frame: 0 }
    }
}

impl Effect for BassBounce {
    fn base(&self) -> &EffectBase {
        &self.base
    }

    fn base_mut(&mut self) -> &mut EffectBase {
        &mut self.base
    }

    /// `CTRenderBassBounce::Randomize` (0x4b0e0d98), then OnSetParams.
    fn randomize(&mut self, rng: &mut dyn Rand) {
        self.jump = rand_double(rng, 0.13, 0.25);
        self.hover = rand_double(rng, 0.05, 0.2);
        self.period = rand_long(rng, 25, 55);
        self.on_set_params();
    }

    /// `CTRenderBassBounce::NormalRender` (0x4b0e0df0).
    fn normal_render(&mut self, rd: &mut RenderData, _rng: &mut dyn Rand) {
        if rd.strong_beat && self.base.fade != Fade::Out {
            self.frame = 0;
            self.scale = self.jump as f32;
        }
        let mut keep = 15.0f64;
        let mut weight = 1.0f32;
        let hover = self.hover as f32;
        let m = safe_mod(self.frame, self.period);
        let x = m as f64 / self.period as f64 * 6.2831854820251465;
        let mut wave = (fsin(x).fmul(hover as f64) + (1.0 - hover as f64)) as f32;
        if self.base.fade == Fade::Out {
            // Ease back to the whole picture as the effect fades out.
            let t = 1.0 - self.base.fade_counter as f64 / self.base.fade_length as f64;
            wave = (wave as f64 * t + (1.0 - t)) as f32;
            keep = t * 15.0;
            weight = (16.0 - keep) as f32;
        }
        let v = (wave as f64 * weight as f64 + keep * self.scale as f64) * 0.0625;
        self.scale = v as f32;
        if v > 1.0 {
            self.scale = 1.0;
        }
        self.frame += 1;
        let (w, h) = (self.base.width, self.base.height);
        let x0 = ftol(w as f64 - w as f64 * self.scale as f64) / 2;
        let y0 = ftol(h as f64 - h as f64 * self.scale as f64) / 2;
        rd.zoom_rect = [x0, y0, w - x0, h - y0];
    }
}

impl BassBounce {
    /// `CTRenderBassBounce::OnSetParams` (0x4b0e0f3e): range checks (always
    /// met by Randomize) and a reset.
    fn on_set_params(&mut self) {
        self.jump = self.jump.clamp(0.01, 0.99);
        self.hover = self.hover.clamp(0.01, 0.99);
        self.period = self.period.clamp(5, 500);
        self.frame = 0;
        self.scale = 1.0;
    }
}
