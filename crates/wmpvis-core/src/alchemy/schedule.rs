//! Render cycles and render steps: which effects run when.
//! `CToleranceEffects`, `CToleranceRenderCycle`, `CToleranceRenderStep`; see
//! `docs/re/alchemy-core.md` §5–6.

use super::effect::{Effect, Fade, kind, set_size};
use super::random::{rand_double, rand_long, rand_long_bias_low, safe_mod};
use super::render_data::RenderData;
use crate::Rand;

/// One slot of a render cycle: keeps `min_count..=max_count` effects of `kind`
/// running for `min_frames..=max_frames`, then picks again.
#[derive(Clone, Debug)]
pub struct RenderStep {
    pub kind: i32,
    pub min_count: i32,
    pub max_count: i32,
    pub min_frames: i32,
    pub max_frames: i32,
    /// Bit 1: bias the count low with 10 draws; else bit 0: 3 draws; else 1 draw.
    pub flags: i32,
    /// Indices into the effect registry, in selection order.
    pub selected: Vec<usize>,
    pub countdown: i32,
    pub force_randomize_next: bool,
}

impl RenderStep {
    pub fn new(kind: i32, min_count: i32, max_count: i32, min_frames: i32, max_frames: i32, flags: i32) -> Self {
        Self {
            kind,
            min_count,
            max_count,
            min_frames,
            max_frames,
            flags,
            selected: Vec::new(),
            countdown: 0,
            force_randomize_next: false,
        }
    }

    /// `CToleranceRenderStep::SelectEffects` (0x4b0daf1f).
    pub fn select_effects(&mut self, effects: &mut [Box<dyn Effect>], rng: &mut dyn Rand) {
        for &i in &self.selected {
            effects[i].base_mut().selected = false;
        }
        self.selected.clear();
        let draws = if self.flags & 2 != 0 { 10 } else { (self.flags & 1) << 1 | 1 };
        let mut n = rand_long_bias_low(rng, self.min_count, self.max_count, draws);
        self.countdown = rand_long(rng, self.min_frames, self.max_frames);
        let count = effects.len() as i32;
        let mut tries = 100;
        while n > 0 && tries > 0 {
            tries -= 1;
            let idx = if tries >= count { rand_long(rng, 0, count - 1) } else { tries } as usize;
            let e = &mut effects[idx];
            if e.base().kind != self.kind || e.base().selected {
                continue;
            }
            // The original's x87 test (FCOMP; TEST AH,0x41; JP) skips unless rand <= weight.
            #[allow(clippy::neg_cmp_op_on_partial_ord)]
            if !(rand_double(rng, 0.0, 1.0) <= e.base().weight as f64) {
                continue;
            }
            self.selected.push(idx);
            if !self.force_randomize_next {
                e.randomize(rng);
            } else {
                e.force_randomize(0, rng);
                self.force_randomize_next = false;
            }
            let b = e.base_mut();
            b.fade = Fade::In;
            b.fade_counter = 0;
            let mut len = self.countdown / 3;
            if rand_long(rng, 10, 90) < len {
                len = rand_long(rng, 10, 90);
            }
            b.fade_length = len;
            b.selected = true;
            n -= 1;
        }
    }

    /// `CToleranceRenderStep::Render` (0x4b0db0dd).
    pub fn render(&mut self, effects: &mut [Box<dyn Effect>], rd: &mut RenderData, rng: &mut dyn Rand) {
        if !rd.frozen {
            self.countdown -= 1;
        }
        if self.countdown < 1 {
            self.select_effects(effects, rng);
        }
        for &i in &self.selected {
            let e = &mut effects[i];
            if e.base().has_mmx && rd.has_mmx {
                e.mmx_render(rd, rng);
            } else {
                e.normal_render(rd, rng);
            }
            let b = e.base_mut();
            match b.fade {
                Fade::In => {
                    let c = b.fade_counter;
                    b.fade_counter += 1;
                    if c >= b.fade_length {
                        b.fade = Fade::Steady;
                        b.fade_counter = 0;
                    }
                }
                Fade::Steady => {
                    if self.countdown <= b.fade_length {
                        b.fade = Fade::Out;
                    }
                }
                Fade::Out => b.fade_counter += 1,
            }
        }
    }
}

/// `CToleranceRenderCycle`: a sequence of steps, all rendered every frame.
#[derive(Clone, Debug)]
pub struct RenderCycle {
    pub name: &'static str,
    pub probability: f64,
    pub min_frames: i32,
    pub max_frames: i32,
    pub steps: Vec<RenderStep>,
}

/// The cycle-scheduling half of `CToleranceEffects`.
#[derive(Clone, Debug)]
pub struct Schedule {
    pub cycles: Vec<RenderCycle>,
    pub cycle_countdown: i32,
    pub current: usize,
}

impl Schedule {
    /// The shipped configuration (`CToleranceEffects::AddEffects`, 0x4b0db836).
    pub fn standard() -> Self {
        use kind::*;
        let s = RenderStep::new;
        Self {
            cycles: vec![RenderCycle {
                name: "Standard Render Cycle",
                probability: 1.0,
                min_frames: 1500,
                max_frames: 7500,
                steps: vec![
                    s(SHIFT, 1, 1, 90, 500, 0),
                    s(FOREGROUND, 1, 2, 50, 350, 2),
                    s(UNUSED_6, 0, 1, 30, 500, 1),
                    s(UNUSED_5, 0, 4, 30, 500, 1),
                    s(UNUSED_6, 0, 1, 30, 500, 1),
                    s(FOREGROUND, 1, 3, 50, 350, 2),
                    s(UNUSED_5, 0, 2, 30, 500, 1),
                    s(BASS, 0, 1, 50, 400, 1),
                ],
            }],
            cycle_countdown: 0,
            current: 0,
        }
    }

    /// `CToleranceEffects::Render` (0x4b0db208).
    pub fn render(&mut self, effects: &mut [Box<dyn Effect>], rd: &mut RenderData, rng: &mut dyn Rand) {
        if self.cycles.is_empty() {
            return;
        }
        if rd.size_changed {
            for e in effects.iter_mut() {
                // Shift's tables cover the surface the picture has (enhanced: the
                // logical surface); everything else keeps the reference geometry.
                let (w, h) = if e.base().kind == kind::SHIFT { rd.shift_size } else { (rd.width, rd.height) };
                set_size(e.as_mut(), w as i32, h as i32, rng);
            }
        }
        if !rd.frozen {
            self.cycle_countdown -= 1;
        }
        if self.cycle_countdown < 1 {
            loop {
                self.current = safe_mod(rng.rand(), self.cycles.len() as i32) as usize;
                let r = rng.rand() % 1000;
                // _ftol truncates toward zero.
                if r <= (self.cycles[self.current].probability * 1000.0) as i32 {
                    break;
                }
            }
            let c = &self.cycles[self.current];
            self.cycle_countdown = safe_mod(rng.rand(), c.max_frames - c.min_frames) + c.min_frames;
        }
        for step in &mut self.cycles[self.current].steps {
            step.render(effects, rd, rng);
        }
    }

    /// `CToleranceEffects::RandomizeRenderStep` (0x4b0dae2c), behind the debug keys `m`/`M`.
    pub fn randomize_step(
        &mut self,
        kind: i32,
        force: bool,
        arg: i32,
        effects: &mut [Box<dyn Effect>],
        rng: &mut dyn Rand,
    ) {
        let Some(cycle) = self.cycles.get_mut(self.current) else { return };
        let Some(step) = cycle.steps.iter_mut().find(|s| s.kind == kind) else { return };
        if force {
            step.countdown = 0;
            step.force_randomize_next = true;
        } else {
            for &i in &step.selected {
                effects[i].force_randomize(arg, rng);
            }
        }
    }
}
