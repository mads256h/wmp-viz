//! Flame, Fountain and Spyro: particles in 3D drawn as tinted sprites, each
//! mirrored about y = 0 in a second colour.

use super::canvas::{Canvas, Mode, gradient};
use crate::x87::{Ext, fcos, fptan, fsin, ftol};
use crate::{MsvcRand, Rand};

type V3 = [f64; 3];

/// `1 / 32767`: `rand()` to [0, 1].
const RAND_UNIT: f64 = 3.051850947599719e-05;
const TWO_PI: f64 = std::f64::consts::TAU;

/// 0x58 bytes: position, velocity, acceleration, age, lifetime.
#[derive(Clone, Copy, Default)]
struct P {
    pos: V3,
    vel: V3,
    acc: V3,
    age: f64,
    life: f64,
    /// Smooth motion: the position and age before the latest step.
    prev: V3,
    prev_age: f64,
}

/// 0x4b8d097e: `sqrt((x² + y²) + z²)`.
fn length(v: &V3) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// 0x4b8d0940.
fn normalize(v: &mut V3) {
    let inv = 1.0 / length(v);
    for c in v {
        *c *= inv;
    }
}

/// 0x4b8d0902.
fn scale(v: &mut V3, s: f64) {
    for c in v {
        *c *= s;
    }
}

impl P {
    /// 0x4b8d0aa0: Euler step.
    fn step(&mut self, dt: f64) {
        self.prev = self.pos;
        self.prev_age = self.age;
        self.age += dt;
        for k in 0..3 {
            self.vel[k] += self.acc[k] * dt;
        }
        for k in 0..3 {
            self.pos[k] += self.vel[k] * dt;
        }
    }

    /// 0x4b8d0b02 with the floor at 0: stops slow particles near it, and reflects
    /// those below it (y grows downwards) at half speed.
    fn bounce(&mut self) {
        if length(&self.vel) < 0.01 && self.pos[1].abs() < 0.1 {
            self.vel = [0.0; 3];
        }
        if self.pos[1] > 0.0 {
            self.pos[1] = 0.0 - self.pos[1];
            self.vel[1] = -self.vel[1];
            scale(&mut self.vel, 0.5);
        }
    }
}

/// The particle list at +0x18 (0x4b8d0b89): a fixed capacity, removal by moving
/// the last particle into the gap.
#[derive(Default)]
struct List {
    p: Vec<P>,
    cap: usize,
}

impl List {
    fn reset(&mut self, cap: usize) {
        self.p.clear();
        self.cap = cap;
    }

    /// 0x4b8d0bee: dropped when full.
    fn add(&mut self, p: &P) {
        if self.p.len() < self.cap {
            self.p.push(*p);
        }
    }

    /// 0x4b8d0d26: steps every particle, last first, removing those past their
    /// lifetime.
    fn step(&mut self, dt: f64) {
        for i in (0..self.p.len()).rev() {
            self.p[i].step(dt);
            let p = &self.p[i];
            if p.age > p.life || p.age.is_nan() || p.life.is_nan() {
                self.p.swap_remove(i);
            }
        }
    }

    /// 0x4b8d0c7f: frees room for `n` by removing the oldest particles; every
    /// particle sharing the greatest age goes at once.
    fn make_room(&mut self, n: usize) {
        if self.cap - self.p.len() >= n {
            return;
        }
        let mut need = self.p.len() - self.cap + n;
        while need != 0 && !self.p.is_empty() {
            let mut max = 0.0;
            for p in &self.p {
                if p.age > max {
                    max = p.age;
                }
            }
            let mut i = 0;
            while i < self.p.len() {
                if self.p[i].age == max {
                    self.p.swap_remove(i);
                    need = need.saturating_sub(1);
                } else {
                    i += 1;
                }
            }
        }
    }
}

/// 0x4b8d2d75: `m · (v, 1)` for the top three rows, sums in the original's order.
fn apply(m: &[f64; 16], v: &V3) -> V3 {
    let z = m[10] * v[2] + m[8] * v[0] + m[9] * v[1] + m[11];
    let y = m[6] * v[2] + m[4] * v[0] + m[5] * v[1] + m[7];
    let x = m[2] * v[2] + m[1] * v[1] + v[0] * m[0] + m[3];
    [x, y, z]
}

/// The camera at +0x20b70 (+0x20b88 in Spyro), set up by 0x4b8d2f25 for a 1×1
/// viewport.
#[derive(Clone)]
struct Camera {
    /// +0: projection.
    proj: [f64; 16],
    /// +0x80: rotation.
    rot: [f64; 16],
    /// +0x180, subtracted after rotating.
    eye: V3,
    /// +0x198, added before rotating (always 0).
    target: V3,
}

impl Camera {
    fn new(eye_y: f64) -> Self {
        let mut proj = [0.0; 16];
        proj[0] = fptan(1.2000000476837158).to_f64();
        proj[5] = fptan(1.0499999523162842).to_f64();
        proj[10] = 1.0344827586206897;
        proj[11] = -1.0344827586206897;
        proj[14] = 1.0;
        let mut rot = [0.0; 16];
        for k in [0, 5, 10, 15] {
            rot[k] = 1.0;
        }
        Self { proj, rot, eye: [0.0, eye_y, 1.0], target: [0.0; 3] }
    }

    /// 0x4b8d30dd: rotates the rotation matrix's first three rows by Euler angles.
    /// The sines and cosines of the first two angles stay on the x87 stack.
    fn rotate(&mut self, a: &V3) {
        let (sa, ca, sb): (Ext, Ext, Ext) = (fsin(a[0]), fcos(a[0]), fsin(a[1]));
        let cb = fcos(a[1]).to_f64();
        let sc = fsin(a[2]).to_f64();
        let cc = fcos(a[2]).to_f64();
        for r in 0..3 {
            let (m0, m1, m2) = (self.rot[4 * r], self.rot[4 * r + 1], self.rot[4 * r + 2]);
            let a = ca.fmul(m2) + sa.fmul(m1);
            let b = ca.fmul(m1) - sa.fmul(m2);
            let c = -sb.fmul(m0) + a * cb;
            let d = m0 * cb + sb.fmul(a);
            self.rot[4 * r] = cc * d - b * sc;
            self.rot[4 * r + 1] = b * cc + d * sc;
            self.rot[4 * r + 2] = c;
        }
    }

    /// 0x4b8d300a: to the viewport, [0, 1] across.
    fn project(&self, v: &V3) -> (f64, f64) {
        let t = &self.target;
        let v = apply(&self.rot, &[t[0] + v[0], t[1] + v[1], t[2] + v[2]]);
        let e = &self.eye;
        let v = apply(&self.proj, &[v[0] - e[0], v[1] - e[1], v[2] - e[2]]);
        let (mut x, mut y) = (v[0], v[1]);
        if v[2] != 0.0 {
            let inv = 1.0 / v[2];
            x *= inv;
            y *= inv;
        }
        (x * 0.5 + 0.5, y * 0.5 + 0.5)
    }
}

/// 0x4b8d0e5e: a grey disc fading from 255 at the centre to 0 at the shorter
/// half side; the rest 0.
fn radial(c: &mut Canvas) {
    let (cx, cy) = (c.w / 2, c.h / 2);
    c.fill(0);
    let m = (cx as f64).min(cy as f64);
    for x in 0..c.w {
        let dx = x - cx;
        for y in 0..c.h {
            let dy = y - cy;
            let q = ((dy * dy + dx * dx) as f64).sqrt() / m;
            if q <= 1.0 {
                let v = ftol(255.0 - q * 255.0) as u8 as u32;
                c.plot(x, y, v << 16 | v << 8 | v);
            }
        }
    }
}

/// A particle layer's numbers a panel edits: particles emitted a frame (pairs in
/// Spyro), the most alive, the closing blur's fade, and Spyro's emitter and camera
/// turns per second.
#[derive(Clone, Copy, PartialEq)]
pub struct Tune {
    pub emit: u32,
    pub cap: usize,
    pub fade: u8,
    pub spin: f64,
    pub turn: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Flame,
    Fountain,
    Spyro,
}

pub struct Particles {
    kind: Kind,
    list: List,
    /// +0x28: particles emitted per frame (pairs in Spyro).
    emit: u32,
    /// +0x2c: 128 colours for the particles, then 128 for their reflections.
    pal: Vec<u32>,
    /// +0x42c: orange sprite; +0x107cc: grey sprite for the reflection.
    sprite: Canvas,
    mirror: Canvas,
    cam: Camera,
    /// Spyro +0x430, +0x438, +0x440: emitter turns per second, camera turns per
    /// second, emitter angle.
    spin: f64,
    turn: f64,
    angle: f64,
    /// Smooth motion: the camera before the latest frame, and how far between it
    /// and now the sprites are drawn (1: now).
    prev_cam: Camera,
    frac: f64,
    /// The closing blur's fade.
    fade: u8,
}

impl Particles {
    pub fn new(kind: Kind) -> Self {
        let (cap, emit) = match kind {
            Kind::Flame => (200, 6),
            Kind::Fountain => (1000, 16),
            Kind::Spyro => (1000, 4),
        };
        Self {
            kind,
            list: List { p: Vec::new(), cap },
            emit,
            pal: Vec::new(),
            sprite: Canvas::default(),
            mirror: Canvas::default(),
            cam: Camera::new(0.0),
            prev_cam: Camera::new(0.0),
            frac: 1.0,
            spin: 0.5,
            turn: 0.1,
            angle: 0.0,
            fade: match kind {
                Kind::Flame => 4,
                Kind::Fountain => 12,
                Kind::Spyro => 10,
            },
        }
    }

    /// 0x4b8d24e5 / 0x4b8d2712 / 0x4b8d294d. `width` is the internal resolution's.
    pub fn init(&mut self, width: i32) {
        let cap = self.list.cap;
        self.list.reset(cap);
        let s = width / 32;
        let mut t = Canvas::new(s, s);
        t.fill(0xff000000);
        radial(&mut t);
        self.sprite = Canvas::new(s, s);
        self.mirror = Canvas::new(s, s);
        self.sprite.fill(0xff000000);
        t.set_tint(0xffff0000);
        t.mode = Mode::Add;
        t.blit(&mut self.sprite, 0.0, 0.0);
        t.set_tint(0xffffff00);
        t.mode = Mode::Average;
        t.blit(&mut self.sprite, 0.0, 0.0);
        self.sprite.mode = Mode::Add;
        self.mirror.fill(0xff000000);
        radial(&mut self.mirror);
        self.mirror.mode = Mode::Add;
        self.pal.clear();
        gradient(0xff000000, 0xffffff00, 0x40, &mut self.pal);
        gradient(0xffffff00, 0xffff0000, 0x40, &mut self.pal);
        gradient(0xff000000, 0xff0000ff, 0x80, &mut self.pal);
        self.cam = Camera::new(if self.kind == Kind::Fountain { -0.7 } else { -0.9 });
        self.cam.rotate(&[0.7, 0.0, 0.0]);
        self.prev_cam = self.cam.clone();
    }

    /// The layer's own part of the frame: emitting, moving, the camera.
    pub fn simulate(&mut self, level: f64, dt: f64, rng: &mut MsvcRand) {
        self.prev_cam.clone_from(&self.cam);
        match self.kind {
            Kind::Flame => self.flame(level, dt, rng),
            Kind::Fountain => self.fountain(level, dt, rng),
            Kind::Spyro => self.spyro(level, dt),
        }
    }

    pub fn len(&self) -> usize {
        self.list.p.len()
    }

    /// Smooth motion: sprites are drawn `frac` of the way from the frame before the
    /// latest to it (1: at it, as the original).
    pub fn set_frac(&mut self, frac: f64) {
        self.frac = frac;
    }

    /// Particle `i`'s two sprites: the viewport position (corner) and tint of its
    /// own, then of its reflection's (`true`).
    pub fn sprites(&self, i: usize) -> [(f64, f64, u32, bool); 2] {
        let mut p = self.list.p[i];
        let (mut x, mut y) = self.cam.project(&p.pos);
        let f = self.frac;
        let age = if f < 1.0 { p.prev_age + (p.age - p.prev_age) * f } else { p.age };
        let idx = if p.life == 0.0 { 0x7f } else { ftol((p.life - age) / p.life * 127.0) as u8 as usize };
        p.pos[1] *= -1.0;
        let (mut mx, mut my) = self.cam.project(&p.pos);
        if f < 1.0 {
            let lerp = |a: f64, b: f64| a + (b - a) * f;
            let (px, py) = self.prev_cam.project(&p.prev);
            p.prev[1] *= -1.0;
            let (pmx, pmy) = self.prev_cam.project(&p.prev);
            (x, y, mx, my) = (lerp(px, x), lerp(py, y), lerp(pmx, mx), lerp(pmy, my));
        }
        [(x, y, self.pal[idx], false), (mx, my, self.pal[idx + 0x80], true)]
    }

    /// The main canvas's fade for the closing blur.
    pub fn fade(&self) -> u8 {
        self.fade
    }

    pub fn tune(&self) -> Tune {
        Tune { emit: self.emit, cap: self.list.cap, fade: self.fade, spin: self.spin, turn: self.turn }
    }

    /// A smaller capacity drops the newest particles over it.
    pub fn set_tune(&mut self, t: Tune) {
        self.emit = t.emit;
        self.list.cap = t.cap;
        self.list.p.truncate(t.cap);
        self.fade = t.fade;
        self.spin = t.spin;
        self.turn = t.turn;
    }

    pub fn render(&mut self, t: &mut Canvas, level: f64, dt: f64, rng: &mut MsvcRand) {
        self.simulate(level, dt, rng);
        for i in (0..self.len()).rev() {
            for (x, y, tint, mirror) in self.sprites(i) {
                let s = if mirror { &mut self.mirror } else { &mut self.sprite };
                s.mode = Mode::Add;
                s.set_tint(tint);
                s.blit(t, x, y);
            }
        }
        t.fade = self.fade();
        t.blur_in_place();
    }

    /// 0x4b8d16bd: a burst around a point above the floor, pulled towards the y
    /// axis and upwards.
    fn flame(&mut self, level: f64, dt: f64, rng: &mut MsvcRand) {
        for _ in 0..self.emit {
            let mut p = P::default();
            let r3 = |rng: &mut MsvcRand| {
                let mut v = [0.0; 3];
                for c in &mut v {
                    *c = rng.rand() as f64 * RAND_UNIT - 0.5;
                }
                v
            };
            p.pos = r3(rng);
            normalize(&mut p.pos);
            scale(&mut p.pos, 0.2);
            scale(&mut p.pos, level * 0.015625);
            p.pos[1] -= 0.5;
            p.vel = r3(rng);
            normalize(&mut p.vel);
            scale(&mut p.vel, 0.2);
            p.life = rng.rand() as f64 * 9.155552842799158e-05;
            self.list.add(&p);
        }
        for p in self.list.p.iter_mut().rev() {
            let (x, z) = (p.pos[0], p.pos[2]);
            let d = (z * z + x * x).sqrt();
            let mut up = -0.4;
            if d != 0.0 {
                let v = -(0.15 / d);
                if v > -0.4 {
                    up = v;
                }
            }
            p.acc[1] = up;
            let (nx, nz) = (-x, -z);
            let mut s = (nz * nz + nx * nx).sqrt() * 10.0;
            if s >= 2.0 || s.is_nan() {
                s = 2.0;
            }
            p.acc[0] = nx * s;
            p.acc[2] = s * nz;
        }
        self.list.step(dt);
    }

    /// 0x4b8d1a75: a ring of 16 particles thrown up when the music is loud enough.
    fn fountain(&mut self, level: f64, dt: f64, rng: &mut MsvcRand) {
        self.list.make_room(self.emit as usize);
        let mut n = self.emit;
        if level * 0.2 < 0.1 {
            n = 0;
        }
        let nf = self.emit as f64;
        for k in (1..=n).rev() {
            let mut p = P::default();
            let base = k as f64 * TWO_PI / nf;
            let a = rng.rand() as f64 * RAND_UNIT * TWO_PI / nf + base;
            p.vel = [fcos(a).to_f64(), -1.0, fsin(a).to_f64()];
            normalize(&mut p.vel);
            scale(&mut p.vel, 0.47);
            p.vel[1] = -0.3 - level * 0.14285714285714285;
            p.acc[1] = 6.0;
            p.life = 2.0;
            self.list.add(&p);
        }
        self.list.step(dt);
        for p in self.list.p.iter_mut().rev() {
            p.bounce();
        }
    }

    /// 0x4b8d1d02: two opposite jets from a turning emitter, more when louder,
    /// with the camera circling.
    fn spyro(&mut self, level: f64, dt: f64) {
        let n = 1u32.wrapping_sub(ftol(level * -0.2) as u32).min(self.emit);
        let step = self.spin / 60.0 * TWO_PI;
        for _ in 0..n {
            let mut p = P { vel: [fcos(self.angle).to_f64(), -1.0, fsin(self.angle).to_f64()], ..P::default() };
            normalize(&mut p.vel);
            scale(&mut p.vel, 0.47);
            p.vel[1] = -0.3 - level * 0.14285714285714285;
            p.acc[1] = 6.0;
            p.life = 4.0;
            self.list.add(&p);
            p.vel[0] *= -1.0;
            p.vel[2] *= -1.0;
            self.list.add(&p);
            self.angle += step;
        }
        self.list.step(dt);
        let mut r = dt * self.turn * TWO_PI;
        if r == 0.0 {
            r = 1.0 / 60.0 * self.turn * TWO_PI;
        }
        self.cam.rotate(&[0.0, r, 0.0]);
        for p in self.list.p.iter_mut().rev() {
            p.bounce();
        }
    }
}
