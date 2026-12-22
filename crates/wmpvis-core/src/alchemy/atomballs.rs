//! `CTStrongRenderAtomBalls`: a ball wandering around the screen and its mirror
//! image through the centre, sized by a spring that follows the bass. On a weak
//! beat they swell, invert colour and are joined by a waveform for 5 frames.
//! See `docs/re/alchemy-atomballs.md`.

use super::effect::{Effect, EffectBase};
use super::effects::EffectSpec;
use super::hi::Place;
use super::random::{rand_double, safe_mod};
use super::render_data::{RenderData, Target};
use super::wave::{Color, LineRender, WaveformRender, interpolate_rgb, random_color};
use crate::Rand;
use crate::surface::Surface;
use crate::x87::{fcos, ftol, round_float};

/// `CTJBall`: a point bouncing inside a rectangle.
#[derive(Clone, Debug, Default)]
pub struct JBall {
    /// `+0x00`, `+0x08`
    pub x: f64,
    pub y: f64,
    /// `+0x10`, `+0x18`
    pub vx: f64,
    pub vy: f64,
    /// `+0x20`: velocity kept per frame without a bounce (0.8f).
    pub friction: f64,
    /// `+0x28`: set by `SetBounceSize`, never read.
    pub bounce_size: (i32, i32),
    /// `+0x30`, `+0x34`
    pub width: i32,
    pub height: i32,
    /// `+0x3c`: bounced off an edge during the last `Move`.
    pub bounced: bool,
}

impl JBall {
    /// `CTJBall::CTJBall` (0x4b0dc4f9).
    pub fn new() -> Self {
        Self { friction: 0.800000011920929, ..Default::default() }
    }

    /// `CTJBall::SetBounceRect` (0x4b0dc525): pulls the ball to the middle
    /// along any axis it is outside of.
    pub fn set_bounce_rect(&mut self, w: i32, h: i32) {
        self.width = w;
        self.height = h;
        if (w as f64) < self.x {
            self.x = (w >> 1) as f64;
        }
        if (h as f64) < self.y {
            self.y = (h >> 1) as f64;
        }
    }

    /// `CTJBall::Move` (0x4b0dc589). The position is never clamped; a ball
    /// outside the rectangle just has its velocity reversed each frame.
    pub fn step(&mut self) {
        self.bounced = false;
        self.x += self.vx;
        self.y += self.vy;
        if self.x < 0.0 || self.x > self.width as f64 {
            self.vx = -self.vx;
            self.bounced = true;
        } else {
            self.vx *= self.friction;
        }
        if self.y < 0.0 || self.y > self.height as f64 {
            self.vy = -self.vy;
            self.bounced = true;
        } else {
            self.vy *= self.friction;
        }
    }
}

pub struct AtomBalls {
    base: EffectBase,
    /// `+0x48`
    pub ball: JBall,
    /// `+0x88`: constructed (consuming `rand()`) but never used.
    _unused_line: LineRender,
    /// `+0xd0`: the size the spring pulls towards (times the level).
    pub target: f64,
    /// `+0xd8`: drawn by Randomize, never read.
    pub target2: f64,
    /// `+0xe0`: ball colour; `+0x104`: rim colour.
    pub color_a: Color,
    pub color_b: Color,
    /// `+0x128`: draw the balls in the inverse of `color_a`.
    pub inverted: bool,
    /// `+0x130`, `+0x138`, `+0x140`, `+0x148`, `+0x150`, `+0x158`: a damped
    /// spring with a push from the level.
    pub size: f64,
    pub stiffness: f64,
    pub velocity: f64,
    pub mass: f64,
    pub push: f64,
    pub damping: f64,
    /// `+0x160`: frames of waveform left after a weak beat.
    pub wave_frames: i32,
    /// `+0x164`
    pub wave: WaveformRender,
}

impl AtomBalls {
    /// `CTStrongRenderAtomBalls::CTStrongRenderAtomBalls` (0x4b0e053a): 30 `rand()`s.
    pub fn new(spec: &EffectSpec, rng: &mut dyn Rand) -> Self {
        let line = LineRender::new(rng);
        let color_a = Color::new(rng);
        let color_b = Color::new(rng);
        let wave = WaveformRender::new(rng);
        Self {
            base: spec.base(),
            ball: JBall::new(),
            _unused_line: line,
            target: 0.0,
            target2: 0.0,
            color_a,
            color_b,
            inverted: false,
            size: 0.0,
            stiffness: 0.0,
            velocity: 0.0,
            mass: 1.0,
            push: 0.800000011920929,
            damping: 0.5,
            wave_frames: 0,
            wave,
        }
    }

    /// `CTStrongRenderAtomBalls::DrawBall` (0x4b0e07e3): a disc blended towards
    /// `color_a` (or its inverse) with a cosine falloff, and a rim blended
    /// towards `color_b`. `t = (r² − d²) / r` is about twice the distance
    /// inside the edge.
    fn draw_ball(&self, surface: &mut Surface, cx: i32, cy: i32, r: i32, strength: f32) {
        let color = if self.inverted { 0xffffff - self.color_a.current } else { self.color_a.current };
        let rr = (r * r) as f64;
        let rf = r as f64;
        let sw = surface.width();
        let px = surface.pixels_mut();
        for x in cx - r..=cx + r {
            let dx = x - cx;
            for y in cy - r..=cy + r {
                let dy = y - cy;
                if x as u32 >= self.base.width as u32 || y as u32 >= self.base.height as u32 {
                    continue;
                }
                let mut t = (rr - (dx * dx + dy * dy) as f64) / rf;
                let i = y as usize * sw + x as usize;
                let mut p = px[i];
                // NaN (r = 0) fails every comparison, as on the x87.
                if t >= 1.0 {
                    let a = 1.0 / rf * t;
                    let k = fcos(a * a * 1.5707963705062866).fmul(strength as f64) as f32;
                    p = interpolate_rgb(color, p, k);
                    px[i] = p;
                }
                if t > -3.140000104904175 && t < 3.140000104904175 {
                    if t < 0.0 {
                        t = -t;
                    }
                    let k = (fcos(t).fadd(1.0) * 0.5) as f32;
                    px[i] = interpolate_rgb(p, self.color_b.current, k);
                }
            }
        }
    }
}

impl Effect for AtomBalls {
    fn base(&self) -> &EffectBase {
        &self.base
    }

    fn base_mut(&mut self) -> &mut EffectBase {
        &mut self.base
    }

    /// `CTStrongRenderAtomBalls::SizeChange` (0x4b0e0a5c). The re-placement
    /// can't trigger: `SetBounceRect` has already pulled the ball inside.
    fn size_change(&mut self, rng: &mut dyn Rand) {
        let (w, h) = (self.base.width, self.base.height);
        self.ball.set_bounce_rect(w, h);
        if (w as f64) < self.ball.x || (h as f64) < self.ball.y {
            self.ball.x = rand_double(rng, 0.0, w as f64);
            self.ball.y = rand_double(rng, 0.0, h as f64);
        }
    }

    /// `CTStrongRenderAtomBalls::Randomize` (0x4b0e066d).
    fn randomize(&mut self, rng: &mut dyn Rand) {
        self.ball.x = safe_mod(rng.rand(), self.base.width) as f64;
        self.ball.y = safe_mod(rng.rand(), self.base.height) as f64;
        self.ball.vx = rand_double(rng, -2.0, 2.0);
        self.ball.vy = rand_double(rng, -2.0, 2.0);
        self.target = rand_double(rng, 9.0, 30.0);
        self.stiffness = 1.0;
        self.damping = rand_double(rng, 0.5, 0.8999999761581421);
        self.mass = 1.0;
        self.target2 = if rng.rand() % 15 == 0 { rand_double(rng, 9.0, 30.0) } else { self.target };
        self.size = self.target;
        let s = round_float(self.target as f32);
        self.ball.bounce_size = (s, s);
        for c in [&mut self.color_a, &mut self.color_b] {
            let len = rng.rand() % 50 + 5;
            let to = random_color(rng);
            let from = random_color(rng);
            c.setup(from, to, len, 1, rng);
        }
    }

    /// `CTStrongRenderAtomBalls::NormalRender` (0x4b0e0ac1).
    fn normal_render(&mut self, rd: &mut RenderData, rng: &mut dyn Rand) {
        self.ball.step();
        if !self.ball.bounced {
            // A random kick of ± the level on each axis.
            self.ball.vx += ((rng.rand() % 2) * 2 - 1) as f64 * rd.level;
            self.ball.vy += ((rng.rand() % 2) * 2 - 1) as f64 * rd.level;
        }
        let bx = round_float(self.ball.x as f32);
        let by = round_float(self.ball.y as f32);
        let mut strength = rd.level as f32;
        let mx = self.base.width - bx;
        let my = self.base.height - by;

        let inv_mass = 1.0 / self.mass;
        self.velocity += (self.target - self.size) * self.stiffness * inv_mass;
        self.velocity = (self.push * rd.level * inv_mass + self.velocity) * self.damping;
        self.size += self.velocity;
        let r = ftol(self.size * rd.level) + 1;
        let (mut r1, mut r2) = (r, r);
        if rd.weak_beat {
            strength = 0.4;
            self.inverted = !self.inverted;
            r1 = r * 2;
            r2 = r * 2;
            self.wave_frames = 5;
        } else if self.wave_frames != 0 {
            // Only the first ball shrinks back.
            r1 = round_float((self.wave_frames as f64 * 0.4 * r as f64) as f32);
        }

        if self.wave_frames != 0 {
            let levels = rd.levels.clone();
            let k = rng.rand() % 6 + 1;
            self.wave.setup_color_transition(self.color_a.current, self.color_b.current, k, rng);
            self.wave.line.setup_render_mode(1, rd.front());
            self.wave.setup_levels_mode(500, 50, 0, 2);
            self.wave.render_waveform(&mut rd.target(), Place::Spread, &levels, bx, by, mx, my, rng);
            self.wave_frames -= 1;
        }
        match rd.target() {
            Target::Px(surface) => {
                self.draw_ball(surface, bx, by, r1, strength);
                self.draw_ball(surface, mx, my, r2, strength);
            }
            Target::Hi(h) => {
                let color = if self.inverted { 0xffffff - self.color_a.current } else { self.color_a.current };
                for (x, y, r) in [(bx, by, r1), (mx, my, r2)] {
                    let (x, y) = h.spread(x as f64 + 0.5, y as f64 + 0.5);
                    h.ball(x, y, r as f64, strength, color, self.color_b.current);
                }
            }
        }
        self.color_a.advance(rng);
        self.color_b.advance(rng);
    }
}
