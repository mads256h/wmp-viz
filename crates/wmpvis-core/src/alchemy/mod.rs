//! Alchemy (`mpvis.dll`, internal name "Tolerance").
//! Reverse-engineering notes: `docs/re/alchemy-core.md`.

pub mod atomballs;
pub mod bassbounce;
pub mod effect;
pub mod effects;
pub mod random;
pub mod render_data;
pub mod schedule;
pub mod shift;
pub mod shift_effects;
pub mod superstar;
pub mod wave;
pub mod wonderwave;

use crate::{MsvcRand, PlayState, Rand, Surface, TimedLevel, Visualization};
use effect::Effect;
use render_data::RenderData;
use schedule::Schedule;

/// Internal resolution of the DirectDraw/GDI path (`CToleranceVis::Allocate`).
pub const DDRAW_SIZE: (usize, usize) = (384, 288);

/// Internal resolution of the Direct3D path, which WMP9 used when available:
/// a square texture picked by window area (`CToleranceVis::AllocateD3D`).
pub fn d3d_size(window_width: u32, window_height: u32) -> usize {
    let area = window_width.wrapping_mul(window_height);
    match area {
        0..30000 => 128,
        30000..40001 => 256,
        40001..1310001 => 512,
        _ => 1024,
    }
}

pub struct Alchemy {
    rng: MsvcRand,
    pub render_data: RenderData,
    pub effects: Vec<Box<dyn Effect>>,
    pub schedule: Schedule,
}

impl Alchemy {
    /// Creates Alchemy at the DirectDraw resolution. `seed` stands in for
    /// `time(NULL)`, which the original passes to `srand`.
    pub fn new(seed: u32) -> Self {
        Self::with_size(DDRAW_SIZE.0, DDRAW_SIZE.1, seed)
    }

    pub fn with_size(width: usize, height: usize, seed: u32) -> Self {
        // Same order as CToleranceVis's constructor: effects are built (and
        // randomize themselves) on msvcrt's initial state, and only then srand.
        let mut rng = MsvcRand::new();
        let render_data = RenderData::new(width, height);
        let effects = effects::standard_effects(&mut rng);
        rng.srand(seed);
        Self { rng, render_data, effects, schedule: Schedule::standard() }
    }

    pub fn rng(&self) -> &MsvcRand {
        &self.rng
    }
}

impl Visualization for Alchemy {
    fn title(&self) -> &str {
        "Alchemy"
    }

    /// `CToleranceVis::Render` → `RenderEffect`.
    fn render(&mut self, levels: &TimedLevel) {
        if levels.state != PlayState::Playing {
            return;
        }
        self.render_data.set_levels(levels);
        self.schedule.render(&mut self.effects, &mut self.render_data, &mut self.rng);
        self.render_data.size_changed = false;
    }

    fn frame(&self) -> &Surface {
        self.render_data.front()
    }

    fn zoom_rect(&self) -> Option<[i32; 4]> {
        let [l, t, r, b] = self.render_data.zoom_rect;
        (l < r && t < b).then_some([l, t, r, b])
    }
}
