//! `CDotPlane` (0xc690 bytes, vtable 0x4b5b8b84): Particle's spectrum grid as an
//! effect. An n×n grid of points (n = `dbl1`), drawn in palette index 0xfe;
//! `dbl2`'s bits 0, 1, 2 turn on rotation about x, y, z.

use super::engine::Engine;
use crate::wmp::particle::{Camera, IDENTITY, Mat, mul, rotation, transform};
use crate::x87::ftol;
use crate::{MsvcRand, PlayState, Rand, TimedLevel};

/// The point array's row stride (+0x1cc, 50 × 50 points of 0x14 bytes).
const STRIDE: usize = 50;

#[derive(Clone, Copy, Debug, Default)]
struct Point {
    pos: [f32; 4],
    speed: f32,
}

pub(super) struct DotPlane {
    /// +8..+0x48.
    pub params: [f64; 8],
    /// +0xb4, +0xb8: the size the camera was set up for.
    size: (i32, i32),
    /// +0xd4.
    camera: Camera,
    points: Vec<Point>,
    /// +0xc51c: the row written next.
    row: i32,
    /// +0xc520.., +0xc52c..: rotation steps and angles.
    counter: [i32; 3],
    angle: [f32; 3],
    /// +0xc538, +0xc578, +0xc5b8.
    rot: [Mat; 3],
    /// +0xc5f8: the translation needs rebuilding.
    moved: bool,
    /// +0xc5fc.
    shift: Mat,
    /// +0xc63c: how far the grid moves towards the eye.
    distance: f32,
    /// +0xc640: the product needs rebuilding.
    dirty: bool,
    /// +0xc644: rotations · translation · camera.
    world: Mat,
    /// +0xc684, +0xc688.
    gravity: f32,
    speed: f32,
}

impl DotPlane {
    pub const FLAGS: u32 = 2;

    /// Ctor 0x4b8c585d, then the reset 0x4b8c4eb0.
    pub fn new() -> Self {
        Self {
            params: [0.0; 8],
            size: (0, 0),
            camera: Camera::new(),
            points: vec![Point::default(); STRIDE * STRIDE],
            row: 0,
            counter: [0; 3],
            angle: [0.0; 3],
            rot: [IDENTITY; 3],
            moved: false,
            shift: [0.0; 16],
            distance: 1.0,
            dirty: true,
            world: [0.0; 16],
            gravity: f32::from_bits(0x3c23d70a), // 0.01
            speed: 0.0,
        }
    }

    /// 0x4b8c4eb0: rotations and translation back to identity, the motion stopped.
    fn reset(&mut self) {
        self.counter = [0; 3];
        self.angle = [0.0; 3];
        self.rot = [IDENTITY; 3];
        self.shift = IDENTITY;
        self.gravity = f32::from_bits(0x3c23d70a);
        self.speed = 0.0;
        self.dirty = true;
    }

    /// 0x4b8c4f9a: the reset, a camera set-up on the next frame, an n of 20..=47,
    /// and each rotation axis on with probability 1/4.
    pub fn randomize(&mut self, rng: &mut MsvcRand) {
        self.reset();
        self.size = (0, 0);
        self.params[0] = (rng.rand() % 28 + 20) as f64;
        let bit = |rng: &mut MsvcRand, b: i32| if rng.rand() % 4 == 0 { b } else { 0 };
        self.params[1] = (bit(rng, 4) | bit(rng, 2) | bit(rng, 1)) as f64;
    }

    /// The grid's size (the original reads past the array beyond 50).
    fn n(&self) -> i32 {
        ftol(self.params[0]).clamp(0, STRIDE as i32)
    }

    fn rebuild(&mut self) {
        let m = mul(&self.rot[0], &self.rot[1]);
        let m = mul(&m, &self.rot[2]);
        let m = mul(&m, &self.shift);
        self.world = mul(&m, &self.camera.combined);
    }

    /// Vtable +0x10 (0x4b8c560b).
    pub fn render(&mut self, levels: &TimedLevel, e: &mut Engine) {
        // The camera from the scale size (enhanced: the reference size).
        let (sw, sh) = e.scale_dims();
        if (e.w, e.h) != self.size {
            self.size = (e.w, e.h);
            let (hw, hh) = ((sw / 2) as f32, (sh / 2) as f32);
            let d = sw as f64 * f32::from_bits(0x3f19999a) as f64; // 0.6
            self.distance = d as f32;
            self.params[3] = d;
            self.moved = true;
            self.dirty = true;
            self.camera.look([hw, hh, hh], [0.0; 3], sw, sh);
            self.rebuild();
        }
        self.update(levels);

        let n = self.n() as usize;
        let (w, h) = (e.w, e.h);
        let dx = if w > h { (w - h) >> 1 } else { 0 };
        // Enhanced: the projection's square centred both ways.
        let m = sw.min(sh);
        let (hx, hy) = ((w - m) as f64 * 0.5, (h - m) as f64 * 0.5);
        for r in 0..n {
            for p in &self.points[r * STRIDE..r * STRIDE + n] {
                let [x, y, _, q] = transform(&p.pos, &self.world);
                if q >= 0.0 || q.is_nan() {
                    continue;
                }
                let k = 1.0 / q as f64;
                if e.hi.is_some() {
                    e.hi_dot(x as f64 * k + hx, k * y as f64 + hy, 0xfe);
                    continue;
                }
                let sx = ftol(x as f64 * k) + dx;
                let sy = ftol(k * y as f64);
                if sx < 0 || sx >= w || sy < 0 || sy >= h {
                    continue;
                }
                e.a[(sy * w + sx) as usize] = 0xfe;
            }
        }
    }

    /// 0x4b8c504a.
    fn update(&mut self, levels: &TimedLevel) {
        let n = self.n();
        if levels.state != PlayState::Paused {
            let mut bin = 1usize;
            let base = self.row as usize * STRIDE;
            let z = -((n as f64 * 0.5) as f32);
            for i in 0..n {
                let mut next = ftol(bin as f64 * f32::from_bits(0x3f8c49ba) as f64) as usize; // 1.096
                if next <= bin {
                    next = bin + 1;
                }
                // Both channels, whatever MediaInfo said.
                let b = levels.frequency[0][bin].max(levels.frequency[1][bin]);
                let y = (b >> 2) as f32 as f64;
                let y = (y * f32::from_bits(0x3c75c28f) as f64 * y) as f32; // 0.015
                self.points[base + i as usize] = Point { pos: [(i - n / 2) as f32, y, z, 1.0], speed: self.speed };
                bin = next;
            }
            self.row += 1;
            // (The same as `row -= n` for a steady size; a grid made smaller or empty
            // in a panel would leave the row past the array.)
            if self.row >= n {
                self.row = if n > 0 { self.row % n } else { 0 };
            }
            // Every row but the new one, oldest first.
            let mut r = self.row;
            for _ in 0..n - 1 {
                if r >= n {
                    r -= n;
                }
                let base = r as usize * STRIDE;
                for p in &mut self.points[base..base + n as usize] {
                    p.pos[2] = (p.pos[2] as f64 + 1.0) as f32;
                    if p.pos[1] > 0.0 {
                        let y = p.pos[1] as f64 - p.speed as f64;
                        p.pos[1] = if y < 0.0 { 0.0 } else { y as f32 };
                        p.speed = (self.gravity as f64 + p.speed as f64) as f32;
                    }
                }
                r += 1;
            }
        }
        let bits = ftol(self.params[1]);
        for axis in 0..3 {
            if bits & (1 << axis) != 0 {
                self.counter[axis] += 1;
                let (m, a) = rotation(axis, self.counter[axis]);
                self.rot[axis] = m;
                self.angle[axis] = a;
                if self.counter[axis] == 300 {
                    self.counter[axis] = 0;
                    self.angle[axis] = 0.0;
                }
                self.dirty = true;
            }
        }
        if self.moved {
            let k = self.distance as f64;
            self.shift = IDENTITY;
            for (t, &c) in self.shift[12..15].iter_mut().zip(&self.camera.dir) {
                *t = (c as f64 * k) as f32;
            }
            self.moved = false;
            self.dirty = true;
        }
        if self.dirty {
            self.rebuild();
            self.dirty = false;
        }
    }
}
