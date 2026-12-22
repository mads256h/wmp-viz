//! `CTRenderWonderWave`: one or two waveforms through the centre, rotating
//! with the music, in colours that drift between two random colours.
//! See `docs/re/alchemy-wonderwave.md`.

use super::effect::{Effect, EffectBase};
use super::effects::EffectSpec;
use super::random::{rand_double, rand_long_bias_low};
use super::render_data::RenderData;
use super::wave::{Color, WaveformRender};
use crate::Rand;
use crate::x87::ftol;

const HALF_PI_F32: f64 = 1.5707963705062866;

pub struct WonderWave {
    base: EffectBase,
    /// `+0x48`: line render mode, 0..=2.
    pub render_mode: i32,
    /// `+0x4c`: most points per waveform, 10..=1023.
    pub points: i32,
    /// `+0x50`: level window (`LevelScale::window`).
    pub window: i32,
    /// `+0x54`: window frequency; the colour ping-pongs `2 * this` times per line.
    pub frequency: i32,
    /// `+0x58`: meant as the amplitude in screen heights, but `NormalRender`
    /// truncates it to an int first, so the waveforms are always flat.
    pub amplitude: f64,
    /// `+0x60`: rotation speed (radians per frame, scaled by the level).
    pub speed: f64,
    /// `+0x68`: rotation: 0 speed·level², 1 speed·level, 2 speed, 3 none.
    pub rotation: i32,
    /// `+0x6c`: line length follows the level.
    pub length_by_level: bool,
    /// `+0x6d`: copied to the waveform's `mirror` by `OnSetParams`.
    pub mirror: bool,
    /// `+0x6e`: draw a second waveform.
    pub second: bool,
    /// `+0x70`: the second waveform's angle: 0 own counter-rotating offset, 1 fixed offset, 2 same angle.
    pub second_mode: i32,
    /// `+0x74`
    pub wave: WaveformRender,
    /// `+0x100`: rotation of the first waveform.
    pub angle: f64,
    /// `+0x108`: offset of the second waveform.
    pub angle2: f64,
    /// `+0x110`, `+0x134`: the colours the waveform's colour runs between.
    pub color_a: Color,
    pub color_b: Color,
}

impl WonderWave {
    /// `CTRenderWonderWave::CTRenderWonderWave` (0x4b0e0033): 24 `rand()`s.
    pub fn new(spec: &EffectSpec, rng: &mut dyn Rand) -> Self {
        let wave = WaveformRender::new(rng);
        let color_a = Color::new(rng);
        let color_b = Color::new(rng);
        Self {
            base: spec.base(),
            render_mode: 0,
            points: 2,
            window: 0,
            frequency: 1,
            amplitude: 0.2,
            speed: 0.0,
            rotation: 0,
            length_by_level: false,
            mirror: false,
            second: false,
            second_mode: 0,
            wave,
            angle: 0.0,
            angle2: 0.0,
            color_a,
            color_b,
        }
    }

    /// `CTRenderWonderWave::OnSetParams` (0x4b0e04c2). The clamps never bite on
    /// randomized values.
    fn on_set_params(&mut self) {
        self.render_mode = self.render_mode.clamp(0, 2);
        self.points = self.points.clamp(10, 0x3ff);
        self.amplitude = self.amplitude.clamp(0.01, 0.99);
        self.window = self.window.clamp(0, 2);
        self.rotation = self.rotation.clamp(0, 3);
        self.frequency = self.frequency.clamp(1, 20);
        self.wave.mirror = self.mirror;
    }
}

impl Effect for WonderWave {
    fn base(&self) -> &EffectBase {
        &self.base
    }

    fn base_mut(&mut self) -> &mut EffectBase {
        &mut self.base
    }

    /// `CTRenderWonderWave::Randomize` (0x4b0e0258).
    fn randomize(&mut self, rng: &mut dyn Rand) {
        self.render_mode = rng.rand() % 3;
        self.points = rng.rand() % 0x200 + 10;
        self.window = rand_long_bias_low(rng, 0, 2, 3);
        self.frequency = rng.rand() % 4 + 1;
        self.amplitude = rand_double(rng, 0.1, 0.425);
        self.speed = rand_double(rng, -0.13, 0.13);
        self.rotation = rng.rand() % 4;
        self.length_by_level = rng.rand() % 2 == 0;
        self.mirror = rng.rand() % 3 == 0;
        self.second = rng.rand() % 3 == 0;
        self.second_mode = rng.rand() % 3;
        self.angle2 = rand_double(rng, -HALF_PI_F32, HALF_PI_F32);
        self.on_set_params();
    }

    /// `CTRenderWonderWave::NormalRender` (0x4b0e034b).
    fn normal_render(&mut self, rd: &mut RenderData, rng: &mut dyn Rand) {
        self.color_a.advance(rng);
        self.color_b.advance(rng);
        let (from, to) = (self.color_b.current, self.color_a.current);
        self.wave.setup_color_transition(from, to, self.frequency * 2, rng);
        self.wave.line.setup_render_mode(self.render_mode, rd.front());
        self.wave.line.blend = 0.1;
        let amplitude = ftol(self.amplitude) * rd.height as i32;
        self.wave.setup_levels_mode(self.points, amplitude, self.window, self.frequency);

        let (w, h) = (rd.width as i32, rd.height as i32);
        let diagonal = ((w * w + h * h) as f64).sqrt();
        let length = if self.length_by_level { (rd.level * diagonal) as f32 } else { diagonal as f32 };
        let (cx, cy) = (self.base.half_width, self.base.half_height);
        let levels = rd.levels.clone();
        // Enhanced: across the whole surface, as it spans the reference's diagonal.
        let stretch = rd.hi.as_ref().map_or(1.0, |h| h.diagonal_ratio());
        let angle = (self.angle + HALF_PI_F32) as f32;
        self.wave.render_waveform_rad(&mut rd.target(), stretch, &levels, cx, cy, angle, length, rng);

        if self.second {
            let angle = match self.second_mode {
                0 => {
                    self.angle2 -= self.speed * rd.level * 0.5;
                    self.angle2 + self.angle
                }
                1 => self.angle2 + self.angle,
                2 => self.angle,
                _ => 0.0,
            };
            self.wave.render_waveform_rad(&mut rd.target(), stretch, &levels, cx, cy, angle as f32, length, rng);
        }

        match self.rotation {
            0 => self.angle += rd.level * rd.level * self.speed,
            1 => self.angle += self.speed * rd.level,
            2 => self.angle += self.speed,
            _ => {}
        }
    }
}
