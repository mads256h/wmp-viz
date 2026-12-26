//! The engine (`obj+4`, ctor 0x4b8c194e): the two 8-bit surfaces, the palette that
//! fades between random gradients, and the blur every preset ends its frame with.

use crate::wmp::ambience::blend;
use crate::x87::{Ext, fcos_ext, fpatan, fsin, fsin_ext, ftol};
use crate::{MsvcRand, Rand};

/// The palette's colours as `0x00BBGGRR` (the bytes of a `PALETTEENTRY` without
/// its flags), the format the blend at 0x4b723888 works in.
pub(super) type Rgb = u32;

pub(super) struct Engine {
    /// +0x3c, +0x40.
    pub w: i32,
    pub h: i32,
    /// +0x74 and +0x78: the picture and the scratch surface (pitch = width, top-down).
    pub a: Vec<u8>,
    pub b: Vec<u8>,
    /// +0x7c: `PaletteLocked`.
    pub locked: bool,
    /// +0x7d: change palettes by themselves (always on).
    auto: bool,
    /// +0x80: frames until the next random palette.
    countdown: i32,
    /// +0x84: a locked palette was loaded and has to be faded to.
    pub dirty: bool,
    /// +0x85.
    fading: bool,
    /// +0x86: fade even though the palette is locked.
    forced: bool,
    /// +0x88, +0x8c: the fade's length and the frames left.
    total: i32,
    remaining: i32,
    /// +0x90: where the fade started.
    from: [Rgb; 256],
    /// +0x490: the palette in use.
    pub pal: [Rgb; 256],
    /// +0x890: where the fade goes.
    pub target: [Rgb; 256],
    /// Enhanced mode: the surfaces are at this native size (see `hi`).
    pub hi: Option<super::hi::Hi>,
    pub blur: crate::wmp::hires::Blur,
    /// Enhanced mode on the GPU: what is done to the picture, recorded (the
    /// surfaces are then empty).
    pub rec: Option<crate::record::Recorder>,
    /// Smooth motion: the latest frame's movement (map and transition), which renders
    /// between frames flow the picture on along (`hi_view`).
    pub flow: Option<(crate::record::Map, Option<(crate::record::Map, u32)>)>,
}

impl Engine {
    pub fn new(w: i32, h: i32) -> Self {
        Self {
            w,
            h,
            a: Vec::new(),
            b: Vec::new(),
            locked: false,
            auto: true,
            countdown: 0,
            dirty: false,
            fading: false,
            forced: false,
            total: 0,
            remaining: 0,
            from: [0; 256],
            // A blue ramp until the first fade.
            pal: core::array::from_fn(|i| (i as u32) << 16),
            target: [0; 256],
            hi: None,
            blur: Default::default(),
            rec: None,
            flow: None,
        }
    }

    /// The size sizes that set a scale are measured against: the surface's, or in
    /// enhanced mode the reference size (see `Hi::rw`).
    pub fn scale_dims(&self) -> (i32, i32) {
        self.hi.map_or((self.w, self.h), |hi| (hi.rw, hi.rh))
    }

    /// The surfaces' size: the logical size, or in enhanced mode the native one.
    pub fn dims(&self) -> (i32, i32) {
        self.hi.map_or((self.w, self.h), |hi| (hi.nw, hi.nh))
    }

    /// Creating the surfaces (0x4b8be06e): both filled with index 0.
    pub fn create_surfaces(&mut self) {
        let (w, h) = self.dims();
        if let Some(rec) = &mut self.rec {
            (self.a, self.b) = (Vec::new(), Vec::new());
            return rec.pass(crate::record::Pass::Reset { w: w as u32, h: h as u32 });
        }
        let n = (w * h) as usize;
        self.a = vec![0; n];
        self.b = vec![0; n];
    }

    /// 0x4b8bf8fd: fade from the current palette to `target` over `frames` frames.
    fn start_fade(&mut self, frames: i32) {
        self.from = self.pal;
        self.total = frames;
        self.remaining = frames;
        self.fading = true;
    }

    /// 0x4b8c0be1, once a frame: true when the palette changed.
    pub fn palette_step(&mut self, rng: &mut MsvcRand) -> bool {
        if self.dirty {
            self.dirty = false;
            self.forced = true;
            self.start_fade(25);
        }
        if self.locked && !self.forced {
            return false;
        }
        if self.fading {
            let t =
                if self.total < 1 { 1.0f32 } else { ((self.total - self.remaining) as f64 / self.total as f64) as f32 };
            for k in 0..256 {
                self.pal[k] = blend(self.from[k], self.target[k], t);
            }
            // The last step is at t = (total - 1) / total: the target itself is never
            // shown.
            self.remaining -= 1;
            if self.remaining < 1 {
                self.forced = false;
                self.fading = false;
                if self.auto {
                    self.countdown = rng.rand() % 600;
                }
            }
            return true;
        }
        if self.auto {
            self.countdown -= 1;
            if self.countdown < 1 {
                self.new_palette(rng);
            }
        }
        false
    }

    /// 0x4b8c040c: a random gradient through 2..=11 colours, dark to bright (or the
    /// reverse) at its ends, then a fade to it.
    fn new_palette(&mut self, rng: &mut MsvcRand) {
        let r1 = rng.rand();
        let descending = rng.rand() % 10 == 0;
        let m = (rng.rand() % if r1 % 10 != 0 { 4 } else { 10 }) as usize;
        let n = m + 2;
        let mut c = [0u32; 12];
        let three = |rng: &mut MsvcRand, f: &dyn Fn(i32) -> u32| {
            let hi = f(rng.rand());
            let mid = f(rng.rand());
            let lo = f(rng.rand());
            hi << 16 | mid << 8 | lo
        };
        c[0] = three(rng, &|r| (r % 32) as u32);
        c[1] = three(rng, &|r| 255 - (r % 32) as u32);
        for ci in c.iter_mut().take(n).skip(2) {
            *ci = three(rng, &|r| (r % 256) as u32);
        }
        let mut key = [0i32; 12];
        for i in 0..n {
            key[i] = ((c[i] >> 16) & 0xff) as i32 + ((c[i] >> 8) & 0xff) as i32 + (c[i] & 0xff) as i32;
        }
        // An exchange sort of only the first m + 1 positions: the two fixed ends can
        // land anywhere, and the order is by brightness only where it reaches.
        for i in 0..=m {
            for j in i + 1..n {
                let swap = if descending { key[i] < key[j] } else { key[j] < key[i] };
                if swap {
                    key.swap(i, j);
                    c.swap(i, j);
                }
            }
        }
        let frames = rng.rand() % 250;
        self.gradient(frames, &c[..n]);
    }

    /// 0x4b8c0373: `target` as equal segments between `c` (the last one ends at
    /// 255), then a fade to it.
    fn gradient(&mut self, frames: i32, c: &[u32]) {
        let n = c.len() as i32;
        if n < 2 {
            return;
        }
        let seg = 256 / (n - 1);
        let mut start = 0;
        for i in 0..(n - 1) as usize {
            let end = if i as i32 == n - 2 { 255 } else { start + seg };
            self.segment(start, end, c[i], c[i + 1]);
            start = end;
        }
        self.start_fade(frames);
    }

    /// 0x4b8bf89f: `target[from..=to]` from `c0` towards `c1` (never reaching it).
    fn segment(&mut self, from: i32, to: i32, c0: u32, c1: u32) {
        if from > to {
            return;
        }
        let len = to - from + 1;
        for j in 0..len {
            let t = (j as f64 / len as f64) as f32;
            self.target[(from + j) as usize] = blend(c0, c1, t);
        }
    }

    /// 0x4b8bfd46: swap the surfaces, then each pixel of the picture is
    /// `ring[sum of the scratch pixel and its 4 neighbours]`. Neighbours wrap: left and
    /// right run on into the previous and next row, up and down across the top and
    /// bottom edges.
    pub fn blur(&mut self, ring: &[u8; 0x500]) {
        if self.hi.is_some() {
            return self.hi_blur(ring);
        }
        core::mem::swap(&mut self.a, &mut self.b);
        let (w, h) = (self.w as usize, self.h as usize);
        let n = w * h;
        let s = &self.b;
        let d = &mut self.a;
        let px = |i: usize| s[i] as usize;
        let wrap = (h - 1) * w;
        for p in w..wrap {
            d[p] = ring[px(p - 1) + px(p + 1) + px(p + w) + px(p - w) + px(p)];
        }
        d[0] = ring[px(w) + px(1) + px(wrap) + px(w - 1) + px(0)];
        for p in 1..w {
            d[p] = ring[px(p + 1) + px(p) + px(p + w) + px(p + wrap) + px(p - 1)];
        }
        for p in wrap..n - 1 {
            d[p] = ring[px(p - wrap) + px(p + 1) + px(p - w) + px(p - 1) + px(p)];
        }
        let p = n - 1;
        d[p] = ring[px(p - w) + px(p) + px(p - wrap) + px(p - w + 1) + px(p - 1)];
    }
}

/// A fade table and the blur ring built from it (the object at preset+0x14 and the
/// stop fade's temporary, 0x4b8bfcf9).
#[derive(Clone)]
pub(super) struct Fade {
    /// +0x504.
    tbl: [u8; 256],
    /// +4: indexed by the sum of 5 pixels.
    pub ring: [u8; 0x500],
}

impl Fade {
    /// 0x4b8bfcf9: identity table and ring.
    pub fn new() -> Self {
        let mut f = Self { tbl: core::array::from_fn(|i| i as u8), ring: [0; 0x500] };
        f.build_ring(false);
        f
    }

    /// 0x4b8bf3c7: `tbl[i] = clamp(i - dec, 1, 255)` for `i` in `lo..=hi`.
    pub fn set_table(&mut self, lo: i32, hi: i32, dec: u8) {
        let (lo, hi) = (lo.max(0), hi.min(255));
        for i in lo..=hi {
            self.tbl[i as usize] = (i - dec as i32).clamp(1, 255) as u8;
        }
    }

    /// 0x4b8bf426: `ring[s] = s / 5`, through the table if asked; never 0 or 255.
    pub fn build_ring(&mut self, through_table: bool) {
        for s in 0..0x500 {
            let mut v = (s / 5) as u8;
            if through_table {
                v = self.tbl[v as usize];
            }
            self.ring[s] = match v {
                0 => 1,
                255 => 254,
                v => v,
            };
        }
    }
}

impl Engine {
    /// 0x4b8c2a8a: a Bresenham line in `c` on the picture, unclipped.
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u8) {
        let w = self.w as isize;
        let mut p = w * y0 as isize + x0 as isize;
        let (mut dy, mut ystep) = (y1 - y0, w);
        if dy < 0 {
            dy = -dy;
            ystep = -w;
        }
        let (mut dx, mut xstep) = (x1 - x0, 1isize);
        if dx < 0 {
            dx = -dx;
            xstep = -1;
        }
        let mut err = 0;
        if dx > dy {
            for _ in 0..=dx {
                self.a[p as usize] = c;
                err += dy;
                p += xstep;
                if err > dx {
                    err -= dx;
                    p += ystep;
                }
            }
        } else {
            for _ in 0..=dy {
                self.a[p as usize] = c;
                err += dx;
                p += ystep;
                if err > dy {
                    err -= dy;
                    p += xstep;
                }
            }
        }
    }

    /// 0x4b8c2bc1: the line with both ends clamped into the surface.
    pub fn cline(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u8) {
        let cx = |x: i32| x.clamp(0, self.w - 1);
        let cy = |y: i32| y.clamp(0, self.h - 1);
        self.line(cx(x0), cy(y0), cx(x1), cy(y1), c);
    }
}

impl Engine {
    /// 0x4b8c2c43: `n` steps from (x0, y0) to (x1, y1) around the pivot (px, py): the
    /// angle moves evenly (`mode` 1: the other way round; 2: as computed; 3: the
    /// short way, 4: the long way), the radius eases by `sin(t)`, t = 0..π/2, and
    /// the colour ramps from `c0` towards `c1`. Dots, or clamped lines when `lines`.
    #[allow(clippy::too_many_arguments)]
    pub fn arc(
        &mut self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        px: i32,
        py: i32,
        n: i32,
        c0: u8,
        c1: u8,
        lines: bool,
        mode: u8,
    ) {
        if n == 0 {
            return;
        }
        let nf = n as f64;
        let cstep = (c1 as i32 - c0 as i32) as f64 / nf;
        let (dx0, dy0, dx1, dy1) = (x0 - px, y0 - py, x1 - px, y1 - py);
        let r0 = ((dx0.wrapping_mul(dx0)).wrapping_add(dy0.wrapping_mul(dy0)) as f64).sqrt();
        let r1 = ((dx1.wrapping_mul(dx1)).wrapping_add(dy1.wrapping_mul(dy1)) as f64).sqrt();
        let dr = r1 - r0;
        // A vertical offset (dx == 0) counts as angle 0. The angles stay in registers:
        // unrounded unless 2π is added.
        let angle = |dx: i32, dy: i32| if dx == 0 { Ext::from_f64(0.0) } else { fpatan(dy as f64, dx as f64) };
        let mut a0 = angle(dx0, dy0);
        let mut a1 = angle(dx1, dy1);
        if a0.hi < 0.0 {
            a0 = Ext::from_f64(a0.fadd(TAU_F));
        }
        if a1.hi < 0.0 {
            a1 = Ext::from_f64(a1.fadd(TAU_F));
        }
        let mut d = a1.fsub(a0);
        let wrap = match mode {
            1 => true,
            2 => false,
            4 => d < PI_F,
            _ => d >= PI_F,
        };
        if wrap {
            d = -(TAU_F - d);
        }
        let astep = d / nf;
        let tstep = PI_F / (nf + nf);
        let (pxf, pyf) = (px as f64, py as f64);
        let (mut t, mut a, mut c) = (0.0f64, a0, c0 as f64);
        let (mut lx, mut ly) = (x0, y0);
        for _ in 0..n.max(0) {
            let rad = fsin(t).fmul(dr) + r0;
            let x = ftol(fcos_ext(a).fmul(rad) + pxf);
            let y = ftol(fsin_ext(a).fmul(rad) + pyf);
            if lines {
                self.cline(lx, ly, x, y, ftol(c) as u8);
                lx = x;
                ly = y;
            } else if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
                self.a[(y * self.w + x) as usize] = ftol(c) as u8;
            }
            t += tstep;
            a = Ext::from_f64(a.fadd(astep));
            c += cstep;
        }
    }
}

/// π and 2π as f32, as doubles.
pub(super) const PI_F: f64 = 3.1415927410125732;
pub(super) const TAU_F: f64 = 6.2831854820251465;
