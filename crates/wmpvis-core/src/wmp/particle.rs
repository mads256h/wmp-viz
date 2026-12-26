//! Particle (`wmp.dll`), see `docs/re/wmp-particle.md`.
//!
//! A 50×50 grid of points in 3D: every frame a new row of 50 points takes its
//! heights from the spectrum, older rows move one unit towards the camera and their
//! points fall. The grid is drawn through a view/projection matrix chain, one pixel
//! per point, coloured by height.
//!
//! The arithmetic follows the x87 code: `f32` values in memory, `f64` on the stack
//! (53-bit precision control), sums in the original's order. Field comments give the
//! original's offsets from the object (property interface at +0, `IWMPEffects` at
//! +4).

use super::dib::pixel_of;
use crate::pace::Pace;
use crate::params::{self, Param};
use crate::raster;
use crate::surface::Surface;
use crate::x87::{fcos, fptan, fsin, ftol};
use crate::{PlayState, TimedLevel, Visualization};

pub const PRESETS: [&str; 2] = ["Particle", "Rotating Particle"];

/// +0xcc94: rows and columns of the grid.
const GRID: usize = 50;
/// The colour table's size (+0xcb4c, 8 bytes an entry).
const COLORS: usize = 41;

pub(super) type Mat = [f32; 16];

pub(super) const IDENTITY: Mat = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// 0x4b8c4b86 sums each element's four products in its own order (`k` of
/// `a[r][k]·b[k][c]`, elements row by row).
const MUL_ORDER: [[usize; 4]; 16] = [
    [2, 1, 0, 3],
    [3, 1, 2, 0],
    [0, 3, 1, 2],
    [2, 0, 3, 1],
    [2, 3, 0, 1],
    [0, 1, 3, 2],
    [0, 3, 2, 1],
    [3, 2, 1, 0],
    [2, 3, 0, 1],
    [1, 0, 3, 2],
    [3, 2, 0, 1],
    [3, 2, 1, 0],
    [2, 3, 0, 1],
    [1, 0, 3, 2],
    [2, 3, 0, 1],
    [3, 2, 1, 0],
];

/// 0x4b8c4b86: `a · b` (row vectors, row-major).
pub(super) fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut out = [0.0; 16];
    for (e, order) in MUL_ORDER.iter().enumerate() {
        let (r, c) = (e / 4, e % 4);
        let mut sum = 0.0f64;
        for (n, &k) in order.iter().enumerate() {
            let p = a[r * 4 + k] as f64 * b[k * 4 + c] as f64;
            sum = if n == 0 { p } else { sum + p };
        }
        out[e] = sum as f32;
    }
    out
}

/// 0x4b8c4e09: the point `p` times `m`; per component the `k` order of `p[k]·m[k][c]`.
pub(super) fn transform(p: &[f32; 4], m: &Mat) -> [f32; 4] {
    const ORDER: [[usize; 4]; 4] = [[3, 2, 1, 0], [3, 0, 2, 1], [3, 0, 2, 1], [3, 0, 2, 1]];
    let mut out = [0.0; 4];
    for (c, order) in ORDER.iter().enumerate() {
        let mut sum = 0.0f64;
        for (n, &k) in order.iter().enumerate() {
            let t = m[k * 4 + c] as f64 * p[k] as f64;
            sum = if n == 0 { t } else { sum + t };
        }
        out[c] = sum as f32;
    }
    out
}

/// Step `n` of the rotation about `axis` (300 steps a turn): the matrix and the
/// stored angle. x: the angle is rounded to f32 first; y, z: the first cosine
/// takes the unrounded angle.
pub(super) fn rotation(axis: usize, n: i32) -> (Mat, f32) {
    rotation_at(axis, n as f64)
}

/// [`rotation`] at a fractional step count (smooth motion).
pub(super) fn rotation_at(axis: usize, n: f64) -> (Mat, f32) {
    let (a, a32) = if axis == 0 {
        let a = (n * f32::from_bits(0x3cab92a6) as f64) as f32; // 2π/300
        (a as f64, a)
    } else {
        let a = n * f32::from_bits(0x40c90fdb) as f64 * f32::from_bits(0x3b5a740e) as f64; // 2π · 1/300
        (a, a as f32)
    };
    let c = fcos(a).to_f32();
    let s = fsin(a32 as f64).to_f32();
    let c32 = fcos(a32 as f64).to_f32();
    let mut m = IDENTITY;
    match axis {
        0 => {
            m[5] = fcos(a32 as f64).to_f32();
            m[6] = -s;
            m[9] = s;
            m[10] = c32;
        }
        1 => {
            m[0] = c;
            m[2] = -s;
            m[8] = s;
            m[10] = c32;
        }
        _ => {
            m[0] = c;
            m[1] = -s;
            m[4] = s;
            m[5] = c32;
        }
    }
    (m, a32)
}

/// 0x4b8c8bcd: scales `v` to length 1 (unless it is 0).
fn normalize(v: &mut [f32; 3]) {
    let [x, y, z] = v.map(|c| c as f64);
    let len = (x * x + y * y + z * z).sqrt();
    if len > 0.0 {
        let r = 1.0 / len;
        for c in v.iter_mut() {
            *c = (r * *c as f64) as f32;
        }
    }
}

/// 0x4b8c8c1b: `a × b`.
fn cross(a: &[f32; 3], b: &[f32; 3]) -> [f32; 3] {
    let [a0, a1, a2] = a.map(|c| c as f64);
    let [b0, b1, b2] = b.map(|c| c as f64);
    [(a1 * b2 - a2 * b1) as f32, (a2 * b0 - b2 * a0) as f32, (a0 * b1 - a1 * b0) as f32]
}

/// The camera (+0x68, set up by 0x4b8c8c98 and 0x4b8c8d68).
#[derive(Clone, Debug)]
pub(super) struct Camera {
    up: [f32; 3],
    /// +0x8c: negative, the image plane's distance.
    near: f32,
    /// +0x90: field of view, radians.
    fov: f32,
    /// +0x114: view · projection.
    pub(super) combined: Mat,
    /// +0x154: unit vector from the target to the eye.
    pub(super) dir: [f32; 3],
}

impl Camera {
    pub(super) fn new() -> Self {
        Self { up: [0.0, 1.0, 0.0], near: -1.0, fov: f32::from_bits(0x3f860a92), combined: [0.0; 16], dir: [0.0; 3] }
    }

    /// 0x4b8c8d68: looks from `eye` at `target` onto a `width`×`height` surface.
    pub(super) fn look(&mut self, eye: [f32; 3], target: [f32; 3], width: i32, height: i32) {
        let mut d = [0usize, 1, 2].map(|i| (eye[i] as f64 - target[i] as f64) as f32);
        normalize(&mut d);
        self.dir = d;
        let [dx, dy, dz] = d.map(|c| c as f64);
        let up = self.up.map(|c| c as f64);
        let dot = dy * up[1] + dz * up[2] + dx * up[0];
        let mut u = [(up[0] - dx * dot) as f32, (up[1] - dy * dot) as f32, (up[2] - dz * dot) as f32];
        normalize(&mut u);
        let mut s = cross(&d, &u);
        normalize(&mut s);
        let e = eye.map(|c| c as f64);
        let [sx, sy, sz] = s.map(|c| c as f64);
        let [ux, uy, uz] = u.map(|c| c as f64);
        let view: Mat = [
            s[0],
            u[0],
            d[0],
            0.0,
            s[1],
            u[1],
            d[1],
            0.0,
            s[2],
            u[2],
            d[2],
            0.0,
            -(sz * e[2] + sy * e[1] + sx * e[0]) as f32,
            -(uz * e[2] + uy * e[1] + ux * e[0]) as f32,
            -(dy * e[1] + dz * e[2] + dx * e[0]) as f32,
            1.0,
        ];

        // The screen box (0, m)-(m, 0) and the view box (-t, -t)-(t, t).
        let m = width.min(height) as f64;
        let near = self.near as f64;
        let t = fptan(self.fov as f64 * 0.5).fmul(near) as f32 as f64;
        let (bx0, bx1, by0, by1) = (-t, t, -t, t);
        let (ax0, ax1, ay0, ay1) = (0.0, m, m, 0.0);
        let f = (near + f32::from_bits(0x3c23d70a) as f64) as f32 as f64; // near + 0.01
        let mut scale_x = 1.0f32;
        if bx1 != bx0 {
            scale_x = ((ax0 - ax1) / (bx0 - bx1)) as f32;
        }
        let mut scale_y = 1.0f32;
        if by1 != by0 {
            scale_y = ((ay1 - ay0) / (by1 - by0)) as f32;
        }
        let mut scale_z = 1.0f32;
        let q = (1000.0 - f) * near * near;
        if q != 0.0 {
            scale_z = ((near - f) * (near - 1000.0) / q) as f32;
        }
        let mut shift_x = 1.0f64;
        if bx1 != bx0 {
            shift_x = (ax1 * bx0 - ax0 * bx1) / (bx0 - bx1);
        }
        let mut shift_z = 1.0f32;
        let r = (f - 1000.0) * near;
        if r != 0.0 {
            shift_z = ((near - 1000.0) * f / r) as f32;
        }
        // The x shift is used for y too.
        let shift = shift_x as f32;
        let proj: Mat =
            [scale_x, 0.0, 0.0, 0.0, 0.0, scale_y, 0.0, 0.0, 0.0, 0.0, scale_z, 0.0, shift, shift, shift_z, 1.0];
        let mut persp = IDENTITY;
        persp[11] = if self.near == 0.0 { -1.0 } else { (-1.0 / near) as f32 };
        let proj = mul(&persp, &proj);
        self.combined = mul(&view, &proj);
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Point {
    pos: [f32; 4],
    /// How fast the point falls.
    speed: f32,
}

/// 0x4b8cbbbf: entries `from..=to` of a colour table, stepping from `c0` towards
/// `c1` in byte arithmetic (the steps are truncated, so `c1` is never reached).
fn ramp(table: &mut [u32; COLORS], from: usize, to: usize, c0: u32, c1: u32) {
    let n = (to - from + 2) as i32;
    let ch = |c: u32, sh: u32| (c >> sh & 0xff) as i32;
    let (dr, dg, db) = ((ch(c1, 0) - ch(c0, 0)) / n, (ch(c1, 8) - ch(c0, 8)) / n, (ch(c1, 16) - ch(c0, 16)) / n);
    table[from] = c0;
    let mut c = c0;
    for e in &mut table[from + 1..=to] {
        let r = (ch(c, 0) + dr) as u32 & 0xff;
        let g = (ch(c, 8) + dg) as u32 & 0xff;
        let b = (ch(c, 16) + db) as u32 & 0xff;
        c = b << 16 | g << 8 | r;
        *e = c;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// +0xcb1c: background `COLORREF`.
    pub background: u32,
    /// +0xcb24..+0xcb44: the five colours of the "Particle" table, low to high.
    pub colors: [u32; 5],
    /// +0xcb14: added to a point's falling speed every frame.
    pub gravity: f32,
    /// +0xcb18: a new point's falling speed.
    pub initial_speed: f32,
}

impl Default for Settings {
    /// The constructor's values (0x4b8cd0af).
    fn default() -> Self {
        Self {
            background: 0,
            colors: [0x0000ff, 0xff00ff, 0xff7070, 0xff7000, 0xffff00],
            gravity: f32::from_bits(0x3c23d70a),
            initial_speed: 0.0,
        }
    }
}

pub struct Particle {
    pub settings: Settings,
    /// The settings, rotations and colour table before a panel's first edit, put back when a
    /// preset is selected: edits do not carry over.
    unedited: Option<(Settings, [bool; 3], [u32; COLORS])>,
    preset: i32,
    /// +0x44, from `MediaInfo`.
    channels: i32,
    /// +0x48 and +0x54.
    eye: [f32; 3],
    target: [f32; 3],
    camera: Camera,
    /// +0x28..+0x30 frame counters and +0x34..+0x3c angles of the x, y and z rotations.
    counter: [i32; 3],
    angle: [f32; 3],
    /// +0xc9c8..+0xc9ca: rotations on.
    rotate: [bool; 3],
    /// +0xc9cb: the translation needs rebuilding; +0xc9cc: so does `world`.
    moved: bool,
    dirty: bool,
    /// +0xc9d0, +0xca10, +0xca50: rotations about x, y, z; +0xca90: translation.
    rot: [Mat; 3],
    shift: Mat,
    /// +0xcad0: everything above times the camera.
    world: Mat,
    /// +0xcb10: the camera's distance setting (100 − the property).
    distance: f32,
    /// +0x678: the grid, `row * 50 + column`; +0xc9c4: the row written next.
    points: Vec<Point>,
    row: usize,
    /// +0xcb4c: colours by height.
    table: [u32; COLORS],
    /// +0x668.. and +0x664: the surface's size and depth when the camera was set up.
    built: Option<(usize, usize)>,
    out: Surface,
    /// Enhanced mode (see [`Visualization::set_enhanced`]), and the last frame's
    /// time stamp, which only enhanced mode reads.
    enhanced: bool,
    last_time: i64,
    /// Smooth motion ([`Visualization::set_step`]): the pace and each axis's turn
    /// in (fractional) frames, 0..300.
    pace: Pace,
    phase: [f64; 3],
}

impl Particle {
    pub fn new(width: usize, height: usize) -> Self {
        let settings = Settings::default();
        let mut p = Self {
            preset: 0,
            channels: 0,
            eye: [64.0, 57.0, f32::from_bits(0x424e1aa0)],
            target: [0.0; 3],
            camera: Camera::new(),
            counter: [0; 3],
            angle: [0.0; 3],
            rotate: [false; 3],
            moved: false,
            dirty: false,
            rot: [IDENTITY; 3],
            shift: IDENTITY,
            world: IDENTITY,
            distance: 0.0,
            points: vec![Point::default(); GRID * GRID],
            row: 0,
            table: [0; COLORS],
            built: None,
            out: Surface::new(width, height),
            enhanced: false,
            last_time: i64::MIN,
            pace: Pace::default(),
            phase: [0.0; 3],
            settings,
            unedited: None,
        };
        p.build_table();
        p
    }

    /// `MediaInfo`: the channel count.
    pub fn media_info(&mut self, channels: i32) {
        self.channels = channels;
    }

    pub fn set_size(&mut self, width: usize, height: usize) {
        if (self.out.width(), self.out.height()) != (width, height) {
            self.out = Surface::new(width, height);
        }
    }

    /// The camera distance property (vtable +0x20, 0x4b8cc7d7): 100 is the default.
    pub fn set_distance(&mut self, d: f32) -> bool {
        // `fcomp`/`jp`: only a negative value is refused, NaN passes.
        if d < 0.0 {
            return false;
        }
        self.distance = -((d as f64 - 100.0) as f32);
        self.moved = true;
        self.dirty = true;
        true
    }

    /// The rotation properties (vtable +0x40, +0x48, +0x38: x, y, z).
    pub fn set_rotation(&mut self, axis: usize, on: bool) {
        self.rotate[axis] = on;
    }

    /// 0x4b8cc695: the "Particle" colour table from `settings.colors`.
    fn build_table(&mut self) {
        let c = self.settings.colors;
        ramp(&mut self.table, 0, 7, c[0], c[1]);
        ramp(&mut self.table, 8, 0x11, c[1], c[2]);
        ramp(&mut self.table, 0x12, 0x1d, c[2], c[3]);
        ramp(&mut self.table, 0x1e, 0x25, c[3], c[4]);
        self.table[0x26..].fill(c[4]);
    }

    /// 0x4b8cbd17: resets the rotations and the camera properties.
    fn reset(&mut self) {
        self.counter = [0; 3];
        self.angle = [0.0; 3];
        self.rot = [IDENTITY; 3];
        self.shift = IDENTITY;
        self.set_distance(100.0);
        self.settings.gravity = f32::from_bits(0x3c23d70a);
        self.settings.initial_speed = 0.0;
        self.dirty = true;
    }

    /// `SetCurrentPreset` (0x4b8ccf62).
    pub fn set_preset(&mut self, preset: i32) -> bool {
        if (0..=1).contains(&preset)
            && let Some((s, rotate, table)) = self.unedited.take()
        {
            self.settings = s;
            self.rotate = rotate;
            self.table = table;
        }
        match preset {
            0 => {
                self.settings.colors = Settings::default().colors;
                self.settings.background = 0;
                self.build_table();
                self.rotate = [false; 3];
                self.reset();
            }
            1 => {
                ramp(&mut self.table, 0, 7, 0xf00080, 0xa000a0);
                ramp(&mut self.table, 8, 0x18, 0xa000a0, 0xa0a000);
                ramp(&mut self.table, 0x19, 0x28, 0xa0a000, 0xffffff);
                // Also srand(time()) and a 250 ms timer; nothing here draws random numbers.
                self.reset();
                self.rotate[0] = true;
            }
            _ => return false,
        }
        self.preset = preset;
        true
    }

    /// 0x4b8cb49d: a new row from the spectrum, the rest move and fall; then the
    /// rotations advance.
    fn update(&mut self, levels: &TimedLevel) {
        // Enhanced: a repeated time stamp (the "same frame" flag the original sets
        // but never reads) adds no row, as when paused.
        let smooth = self.enhanced && self.pace.smooth();
        let repeated = self.enhanced && !smooth && levels.time_stamp == self.last_time;
        self.last_time = levels.time_stamp;
        if levels.state != PlayState::Paused && smooth {
            self.advance_smooth(levels);
        } else if levels.state != PlayState::Paused && !repeated {
            let mut bin = 1usize;
            let base = self.row * GRID;
            for i in 0..GRID {
                let mut next = ftol(bin as f64 * f32::from_bits(0x3f8c49ba) as f64) as usize; // 1.096
                if next <= bin {
                    next = bin + 1;
                }
                let mut b = levels.frequency[0][bin];
                if self.channels > 1 {
                    b = b.max(levels.frequency[1][bin]);
                }
                let h = (b >> 2) as f32 as f64;
                let h = (h * f32::from_bits(0x3c75c28f) as f64 * h) as f32; // 0.015
                self.points[base + i] =
                    Point { pos: [(i as i32 - 25) as f32, h, -25.0, 1.0], speed: self.settings.initial_speed };
                bin = next;
            }
            self.row = (self.row + 1) % GRID;
            // Every row but the new one, oldest first.
            for k in 0..GRID - 1 {
                let r = (self.row + k) % GRID;
                for p in &mut self.points[r * GRID..(r + 1) * GRID] {
                    p.pos[2] = (p.pos[2] as f64 + 1.0) as f32;
                    if p.pos[1] > 0.0 {
                        let y = p.pos[1] as f64 - p.speed as f64;
                        p.pos[1] = if y < 0.0 { 0.0 } else { y as f32 };
                        p.speed = (self.settings.gravity as f64 + p.speed as f64) as f32;
                    }
                }
            }
        }
        for axis in 0..3 {
            if self.rotate[axis] {
                if smooth {
                    self.turn_smooth(axis);
                } else {
                    self.turn(axis);
                }
            }
        }
        if self.moved {
            let d = self.camera.dir;
            let k = self.distance as f64;
            self.shift = IDENTITY;
            for (t, &c) in self.shift[12..15].iter_mut().zip(&d) {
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

    /// One step of the rotation about `axis` (300 steps a turn).
    fn turn(&mut self, axis: usize) {
        self.counter[axis] += 1;
        let (m, a32) = rotation(axis, self.counter[axis]);
        self.rot[axis] = m;
        self.angle[axis] = a32;
        if self.counter[axis] == 300 {
            self.counter[axis] = 0;
            self.angle[axis] = 0.0;
        }
        self.dirty = true;
    }

    /// The rotations, the translation and the camera, multiplied left to right.
    /// Smooth motion: a row of the spectrum is born each whole frame (as old as the
    /// renders are into the frame), and the rows move and fall a step at a time.
    fn advance_smooth(&mut self, levels: &TimedLevel) {
        let s = self.pace.step();
        let born = self.pace.tick().min(GRID as u32) as usize;
        for _ in 0..born {
            let mut bin = 1usize;
            let base = self.row * GRID;
            for i in 0..GRID {
                let mut next = ftol(bin as f64 * f32::from_bits(0x3f8c49ba) as f64) as usize;
                if next <= bin {
                    next = bin + 1;
                }
                let mut b = levels.frequency[0][bin];
                if self.channels > 1 {
                    b = b.max(levels.frequency[1][bin]);
                }
                let h = (b >> 2) as f32 as f64;
                let h = (h * f32::from_bits(0x3c75c28f) as f64 * h) as f32;
                let z = (-25.0 + self.pace.frac()) as f32;
                self.points[base + i] =
                    Point { pos: [(i as i32 - 25) as f32, h, z, 1.0], speed: self.settings.initial_speed };
                bin = next;
            }
            self.row = (self.row + 1) % GRID;
        }
        // Every row but those just born.
        for k in 0..GRID - born {
            let r = (self.row + k) % GRID;
            for p in &mut self.points[r * GRID..(r + 1) * GRID] {
                p.pos[2] = (p.pos[2] as f64 + s) as f32;
                if p.pos[1] > 0.0 {
                    let y = p.pos[1] as f64 - p.speed as f64 * s;
                    p.pos[1] = if y < 0.0 { 0.0 } else { y as f32 };
                    p.speed = (self.settings.gravity as f64 * s + p.speed as f64) as f32;
                }
            }
        }
    }

    /// Smooth motion's [`turn`](Self::turn): a step of the turn per render.
    fn turn_smooth(&mut self, axis: usize) {
        self.phase[axis] = (self.phase[axis] + self.pace.step()) % 300.0;
        let (m, a32) = rotation_at(axis, self.phase[axis]);
        self.rot[axis] = m;
        self.angle[axis] = a32;
        self.dirty = true;
    }

    fn rebuild(&mut self) {
        let m = mul(&self.rot[0], &self.rot[1]);
        let m = mul(&m, &self.rot[2]);
        let m = mul(&m, &self.shift);
        self.world = mul(&m, &self.camera.combined);
    }
}

impl Particle {
    /// Enhanced mode: round points of the original's size (`k = min(w/384, h/288)`
    /// pixels) at their exact projected positions, centred in both directions, and
    /// everything drawn shown (no present rectangle).
    fn draw_enhanced(&mut self) {
        let out = &mut self.out;
        let (wi, hi) = (out.width() as i32, out.height() as i32);
        out.pixels_mut().fill(pixel_of(self.settings.background) & 0xffffff);
        let k = (wi as f64 / 384.0).min(hi as f64 / 288.0);
        let (dx, dy) = (((wi - wi.min(hi)) / 2) as f64, ((hi - wi.min(hi)) / 2) as f64);
        for p in &self.points {
            let [x, y, _, q] = transform(&p.pos, &self.world);
            if q >= 0.0 || q.is_nan() {
                continue;
            }
            let r = 1.0 / q as f64;
            // The original's point covers pixel (sx, sy): centre it there.
            let (sx, sy) = (x as f64 * r + dx + 0.5, y as f64 * r + dy + 0.5);
            let i = ftol(p.pos[1] as f64).clamp(0, COLORS as i32 - 1) as usize;
            raster::disc(out, sx, sy, k, pixel_of(self.table[i]));
        }
    }
}

impl Visualization for Particle {
    fn title(&self) -> &str {
        "Particle"
    }

    /// `Render` (0x4b8cc084).
    fn render(&mut self, levels: &TimedLevel) {
        let (w, h) = (self.out.width(), self.out.height());
        if w == 0 || h == 0 {
            return;
        }
        let bg = pixel_of(self.settings.background);
        if levels.state == PlayState::Stopped {
            self.out.pixels_mut().fill(bg & 0xffffff);
            return;
        }
        if self.built != Some((w, h)) {
            self.camera.look(self.eye, self.target, w as i32, h as i32);
            self.rebuild();
            self.built = Some((w, h));
        }
        self.update(levels);
        if self.enhanced {
            self.draw_enhanced();
            return;
        }

        let out = &mut self.out;
        out.pixels_mut().fill(bg);
        let (wi, hi) = (w as i32, h as i32);
        // The bounds of what was drawn, tracked with `if < min ... else if > max`: a
        // point that lowers the minimum is never checked against the maximum.
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (wi, 0, hi, 0);
        // Centred horizontally only.
        let dx = if wi > hi { (wi - hi) >> 1 } else { 0 };
        for p in &self.points {
            let [x, y, _, q] = transform(&p.pos, &self.world);
            if q >= 0.0 || q.is_nan() {
                continue;
            }
            let k = 1.0 / q as f64;
            let sx = ftol(x as f64 * k) + dx;
            let sy = ftol(k * y as f64);
            if sx < 0 || sx >= wi || sy < 0 || sy >= hi {
                continue;
            }
            let i = ftol(p.pos[1] as f64).clamp(0, COLORS as i32 - 1) as usize;
            out.row_mut(sy as usize)[sx as usize] = pixel_of(self.table[i]);
            if sx < min_x {
                min_x = sx;
            } else if sx > max_x {
                max_x = sx;
            }
            if sy < min_y {
                min_y = sy;
            } else if sy > max_y {
                max_y = sy;
            }
        }
        // Only [min, min + max + 1) is copied to the window; the rest is filled with
        // the background, which can cover points drawn right of or below it.
        let (r, b) = (min_x + max_x + 1, min_y + max_y + 1);
        let fill = bg & 0xffffff;
        for y in 0..hi {
            let row = out.row_mut(y as usize);
            if y < min_y || y >= b {
                row.fill(fill);
            } else {
                row[..min_x.min(wi) as usize].fill(fill);
                row[r.min(wi) as usize..].fill(fill);
            }
        }
    }

    fn frame(&self) -> &Surface {
        &self.out
    }

    fn resize(&mut self, width: usize, height: usize) {
        self.set_size(width, height);
    }

    /// Enhanced Particle: see `draw_enhanced`; repeated time stamps add no row.
    fn set_enhanced(&mut self, on: bool) -> bool {
        self.enhanced = on;
        true
    }

    fn set_step(&mut self, step: f64) -> bool {
        self.pace.set(step);
        true
    }

    fn enhanced(&self) -> bool {
        self.enhanced
    }

    fn preset_names(&self) -> &[&'static str] {
        &PRESETS
    }

    fn current_preset(&self) -> usize {
        self.preset as usize
    }

    fn select_preset(&mut self, index: usize) -> bool {
        i32::try_from(index).is_ok_and(|i| self.set_preset(i))
    }

    /// The property interface's settings, rotations and camera distance.
    fn params(&self) -> Vec<Param> {
        use params::Kind::*;
        let mut v = vec![
            Param::new("gravity", "Gravity", "Particles", Float { min: 0.0, max: 0.2 }),
            Param::new("initial_speed", "Initial speed", "Particles", Float { min: -2.0, max: 2.0 }),
            Param::new("distance", "Camera distance", "Camera", Float { min: 0.0, max: 200.0 }),
            Param::new("rotate_x", "Rotate about x", "Camera", Bool),
            Param::new("rotate_y", "Rotate about y", "Camera", Bool),
            Param::new("rotate_z", "Rotate about z", "Camera", Bool),
            Param::new("background", "Background", "Colours", Color),
        ];
        for (k, label) in ["Lowest", "Low", "Middle", "High", "Highest"].into_iter().enumerate() {
            v.push(Param::new(format!("color{}", k + 1), label, "Colours", Color));
        }
        v
    }

    fn param(&self, index: usize) -> Option<f64> {
        let s = &self.settings;
        Some(match index {
            0 => s.gravity as f64,
            1 => s.initial_speed as f64,
            2 => 100.0 - self.distance as f64,
            3..=5 => self.rotate[index - 3] as u8 as f64,
            6 => s.background as f64,
            7..=11 => s.colors[index - 7] as f64,
            _ => return None,
        })
    }

    /// A colour rebuilds the "Particle" table from the five colours (Rotating
    /// Particle's own table is replaced).
    fn set_param(&mut self, index: usize, value: f64) -> bool {
        let Some(v) = self.params().get(index).and_then(|p| p.clamp(value)) else { return false };
        self.unedited.get_or_insert_with(|| (self.settings.clone(), self.rotate, self.table));
        match index {
            0 => self.settings.gravity = v as f32,
            1 => self.settings.initial_speed = v as f32,
            2 => return self.set_distance(v as f32),
            3..=5 => self.set_rotation(index - 3, v != 0.0),
            6 => self.settings.background = v as u32,
            7..=11 => {
                self.settings.colors[index - 7] = v as u32;
                self.build_table();
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ramp_steps_bytewise() {
        let mut t = [0u32; COLORS];
        // red 0xff -> 0x00 over 8 entries + 1: step -28.
        ramp(&mut t, 0, 7, 0x0000ff, 0x000000);
        assert_eq!(t[0], 0xff);
        assert_eq!(t[1], 0xff - 28);
        assert_eq!(t[7], 0xff - 7 * 28);
    }

    #[test]
    fn identity_product() {
        let m: Mat = core::array::from_fn(|i| i as f32);
        assert_eq!(mul(&IDENTITY, &m), m);
        assert_eq!(mul(&m, &IDENTITY), m);
    }
}
