//! `CTRenderSuperStar`: a star polygon of waveforms around the centre. Its size
//! follows the bass, its spin the treble. See `docs/re/alchemy-superstar.md`.

use super::effect::{Effect, EffectBase};
use super::effects::EffectSpec;
use super::hi::Place;
use super::random::rand_double;
use super::render_data::RenderData;
use super::wave::{Color, LineRender, WaveformRender};
use crate::Rand;
use crate::x87::{fcos, fsin, ftol};

/// `2π` as a float constant widened to double.
const TWO_PI_F32: f64 = 6.2831854820251465;

pub struct SuperStar {
    base: EffectBase,
    /// `+0x48`: constructed (consuming `rand()`) but never used.
    _unused_line: LineRender,
    /// `+0x88`: radius as a fraction of half the height, at full bass.
    pub scale: f64,
    /// `+0x90`: spin per unit of treble.
    pub speed: f64,
    /// `+0x98`: number of star points (segments = points + 1).
    pub points: i32,
    /// `+0x9c`, `+0xc0`: the colours the waveform's colour runs between.
    pub color_a: Color,
    pub color_b: Color,
    /// `+0xe8`: rotation, wrapped when it passes 2π (but not below 0).
    pub angle: f64,
    /// `+0xf8`
    pub wave: WaveformRender,
}

impl SuperStar {
    /// `CTRenderSuperStar::CTRenderSuperStar` (0x4b0dfca0): 30 `rand()`s. It
    /// leaves `scale`, `speed` and `points` unset; the scheduler always
    /// randomizes an effect before rendering it.
    pub fn new(spec: &EffectSpec, rng: &mut dyn Rand) -> Self {
        let line = LineRender::new(rng);
        let color_a = Color::new(rng);
        let color_b = Color::new(rng);
        let wave = WaveformRender::new(rng);
        Self {
            base: spec.base(),
            _unused_line: line,
            scale: 0.0,
            speed: 0.0,
            points: 0,
            color_a,
            color_b,
            angle: 0.0,
            wave,
        }
    }
}

impl Effect for SuperStar {
    fn base(&self) -> &EffectBase {
        &self.base
    }

    fn base_mut(&mut self) -> &mut EffectBase {
        &mut self.base
    }

    /// `CTRenderSuperStar::Randomize` (0x4b0dfd98).
    fn randomize(&mut self, rng: &mut dyn Rand) {
        self.scale = rand_double(rng, 0.2, 1.0);
        self.points = rng.rand() % 12 + 3;
        if self.points == 5 || self.points == 6 {
            self.points += if rng.rand() % 3 == 0 { 15 } else { 2 };
        }
        self.speed = rand_double(rng, -0.3, 0.3);
    }

    /// `CTRenderSuperStar::NormalRender` (0x4b0dfe21).
    fn normal_render(&mut self, rd: &mut RenderData, rng: &mut dyn Rand) {
        let f = &rd.levels.frequency;
        let bass = f[1][4] as i32 + f[1][6] as i32 + f[1][2] as i32 + f[0][5] as i32 + f[0][3] as i32 + f[0][1] as i32;
        let treble = f[1][0x1f8] as i32
            + f[1][0x1fa] as i32
            + f[1][0x1f6] as i32
            + f[0][0x1f9] as i32
            + f[0][0x1f7] as i32
            + f[0][0x1f5] as i32;
        let (w2, h2) = ((rd.width as i32) >> 1, (rd.height as i32) >> 1);
        let radius = bass as f64 * 0.0008333333333333334 * (h2 as f64 * self.scale);
        let spin = treble as f64 * 0.0016666666666666668;

        // Each step jumps about half way round: a star rather than a polygon.
        let n = self.points;
        let mut jump = (n >> 1) + 1;
        if n == 10 || n == 14 {
            jump += 1;
        }
        let step = TWO_PI_F32 / n as f64 * jump as f64;

        self.angle += spin * self.speed;
        if self.angle > TWO_PI_F32 {
            self.angle -= TWO_PI_F32;
        }
        let mut px = ftol(fcos(self.angle).fmul(radius)) + w2;
        let mut py = ftol(fsin(self.angle).fmul(radius)) + h2;

        self.color_a.advance(rng);
        self.color_b.advance(rng);
        let mut a = self.angle;
        let levels = rd.levels.clone();
        let (from, to) = (self.color_a.current, self.color_b.current);
        self.wave.setup_color_transition(from, to, 3, rng);
        // Mode 3 draws like mode 2 but keeps the previous margin (0).
        self.wave.line.setup_render_mode(3, rd.front());
        let mut target = rd.target();
        self.wave.line.blend = 0.5;
        self.wave.setup_levels_mode(50, 50, 0, 2);
        for _ in 0..=n {
            a += step;
            let x = ftol(fcos(a).fmul(radius)) + w2;
            let y = ftol(fsin(a).fmul(radius)) + h2;
            self.wave.render_waveform(&mut target, Place::Centred, &levels, px, py, x, y, rng);
            (px, py) = (x, y);
        }
    }
}
