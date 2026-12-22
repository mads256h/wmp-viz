//! `CToleranceShift`: every frame, the previous image is remapped through a
//! displacement table and blurred. Tables come from one or two shift functions
//! (`shift_effects`). New tables are built incrementally, three rows per frame,
//! and the switch can be smoothed by 22 interpolated tables.
//! See `docs/re/alchemy-shift.md`.

use super::effect::{Effect, EffectBase};
use super::effects::EffectSpec;
use super::random::{rand_long, rand_long_bias_low, safe_mod};
use super::render_data::RenderData;
use super::shift_effects::ShiftChild;
use crate::Rand;
use crate::x87::{fsin, ftol};

pub const TRANSITION_STEPS: usize = 22;

/// `CToleranceShiftData`: a displacement table (`dst[i] = src[table[i]]`) that
/// may be only partially built.
#[derive(Clone, Debug, Default)]
pub struct ShiftData {
    /// `+4`. Empty when not allocated.
    pub table: Vec<u32>,
    /// `+8`: rows `progress..` still need building.
    pub incomplete: bool,
    /// `+0xc`: first row not built yet.
    pub progress: i32,
    /// Rows built at the reference height's pace (enhanced mode builds a taller
    /// logical table in step with it); `progress` itself otherwise.
    pub ref_progress: i32,
}

impl ShiftData {
    fn free(&mut self) {
        self.table = Vec::new();
        self.progress = 0;
        self.ref_progress = 0;
        self.incomplete = true;
    }

    fn allocate(&mut self, w: i32, h: i32) {
        self.table = vec![0; (w * h) as usize];
        self.progress = 0;
        self.ref_progress = 0;
        self.incomplete = true;
    }

    fn allocated(&self) -> bool {
        !self.table.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Current,
    Transition(usize),
}

pub struct Shift {
    base: EffectBase,
    /// `+0x48`: how the transition index advances (0 sine ease, 1 every n frames, 2 random).
    pub transition_mode: i32,
    /// `+0x4c`: transition speed parameter.
    pub transition_speed: i32,
    pub children: Vec<ShiftChild>,
    /// `+0x60`, `+0x64`: the shift(s) of the current table.
    pub current: Option<usize>,
    pub current2: Option<usize>,
    /// `+0x68`, `+0x6c`: the shift(s) of the table being built.
    pub next: Option<usize>,
    pub next2: Option<usize>,
    /// `+0x70`, `+0x8c`. `cur`/`nxt` (`+0x310`/`+0x314`) index into this.
    pub data: [ShiftData; 2],
    cur: usize,
    nxt: usize,
    /// `+0xa8`: interpolation tables between the current and next table.
    pub transitions: Vec<ShiftData>,
    /// `+0x318`: transitions allowed (render data `+0x30` clear; always in practice).
    allow_transitions: bool,
    /// `+0x319`, `+0x31c`, `+0x320`.
    pub in_transition: bool,
    pub transition_index: i32,
    pub transition_counter: i32,
    /// `+0x324`: `row_offset[y] = width * y`, `y` in `0..=height`.
    row_offset: Vec<i32>,
    /// `+0x328`: `mult[k][p] = trunc((p - width) * (k + 1) / 23)`, `p` in `0..2*width`.
    mult: Vec<Vec<i16>>,
    /// The `width` in `mult`'s definition (the larger side, see
    /// `build_multiplication_tables`).
    mult_offset: i32,
    /// The reference height (the render data's), whose pace tables are built at.
    ref_height: i32,
}

impl Shift {
    /// `CToleranceShift::CToleranceShift` (0x4b0de853) plus the children added by
    /// `CToleranceEffects::AddShiftEffect` (0x4b0db339).
    pub fn new(spec: &EffectSpec, rng: &mut dyn Rand) -> Self {
        let mut children = Vec::with_capacity(10);
        for _ in 0..4 {
            children.push(ShiftChild::oscope(rng));
        }
        children.push(ShiftChild::linear());
        children.push(ShiftChild::linear());
        children.push(ShiftChild::stretch());
        children.push(ShiftChild::stretch());
        children.push(ShiftChild::snafu());
        children.push(ShiftChild::snafu());
        let empty = || ShiftData { table: Vec::new(), incomplete: true, progress: 0, ref_progress: 0 };
        Self {
            base: spec.base(),
            transition_mode: 0,
            transition_speed: 1,
            children,
            current: None,
            current2: None,
            next: None,
            next2: None,
            data: [empty(), empty()],
            cur: 0,
            nxt: 1,
            transitions: (0..TRANSITION_STEPS).map(|_| empty()).collect(),
            allow_transitions: false,
            in_transition: false,
            transition_index: 0,
            transition_counter: 0,
            row_offset: Vec::new(),
            mult: Vec::new(),
            mult_offset: 0,
            ref_height: 0,
        }
    }

    /// `CToleranceShift::BuildMultiplicationTables` (0x4b0de317).
    fn build_multiplication_tables(&mut self) {
        let (w, h) = (self.base.width, self.base.height);
        self.row_offset = (0..=h).map(|y| w * y).collect();
        let step = (1.0f32 / 23.0) as f64; // the binary stores 1/23 as a float: 0.043478261679410934
        // The original indexes both axes from `width`, which only fits a surface no
        // taller than wide (every original size); enhanced mode's tall surfaces need
        // the larger side.
        let m = w.max(h);
        self.mult_offset = m;
        self.mult = (0..TRANSITION_STEPS)
            .map(|k| {
                let f = (k + 1) as f64 * step;
                (0..2 * m).map(|p| ftol((p - m) as f64 * f) as i16).collect()
            })
            .collect();
    }

    /// Applies one or two shift functions to `(x0, y0)`, like the inner loops of
    /// `CompleteTable` and `BuildNextTable`.
    #[inline]
    fn map(a: &ShiftChild, b: Option<&ShiftChild>, x0: i32, y0: i32) -> (i32, i32) {
        let (mut x, mut y) = (x0, y0);
        a.form_shift(&mut x, &mut y);
        if x as u32 >= a.base.width as u32 {
            x = if a.out_of_range_identity { x0 } else { a.fallback.0 };
        }
        if y as u32 >= a.base.height as u32 {
            y = if a.out_of_range_identity { y0 } else { a.fallback.1 };
        }
        if let Some(b) = b {
            let (x1, y1) = (x, y);
            b.form_shift(&mut x, &mut y);
            if x as u32 >= b.base.width as u32 {
                x = if b.out_of_range_identity { x1 } else { b.fallback.0 };
            }
            if y as u32 >= b.base.height as u32 {
                y = if b.out_of_range_identity { y1 } else { b.fallback.1 };
            }
            x = (x0 + x) >> 1;
            y = (y + y0) >> 1;
        }
        (x, y)
    }

    /// `CToleranceShift::CompleteTable` (0x4b0ddeb2): builds the remaining rows.
    fn complete_table(&mut self, which: usize, a: Option<usize>, b: Option<usize>) {
        let data = &mut self.data[which];
        if !data.allocated() || self.row_offset.is_empty() {
            return;
        }
        let a = &self.children[a.expect("CompleteTable without a shift")];
        let b = b.map(|i| &self.children[i]);
        let (w, h) = (self.base.width, self.base.height);
        let mut y = data.progress;
        let mut p = (w * y) as usize;
        while y < h {
            for x in 0..w {
                let (nx, ny) = Self::map(a, b, x, y);
                data.table[p] = (self.row_offset[ny as usize] + nx) as u32;
                p += 1;
            }
            y += 1;
        }
        data.progress = y;
        data.ref_progress = self.ref_height;
        data.incomplete = false;
    }

    /// `CToleranceShift::BuildNextTable` (0x4b0ddff0): builds up to three more rows
    /// of the next table, and of the transition tables towards it.
    fn build_next_table(&mut self) {
        let (w, h) = (self.base.width, self.base.height);
        let nxt = self.nxt;
        if !self.data[nxt].allocated() || !self.data[nxt].incomplete || self.row_offset.is_empty() {
            return;
        }
        let mut with_transitions = self.transitions[0].allocated() && self.data[self.cur].allocated();
        if with_transitions && self.transitions.iter().any(|t| !t.allocated()) {
            with_transitions = false;
        }
        let a = &self.children[self.next.expect("BuildNextTable without a next shift")];
        let b = self.next2.map(|i| &self.children[i]);
        let mut y = self.data[nxt].progress as u32;
        let mut p = self.row_offset[y as usize] as usize;
        // Three rows a frame of the reference height; a taller table as many as
        // keep it in step, so it is complete at the same frame.
        let rh = self.ref_height;
        let mut r = self.data[nxt].ref_progress;
        for _ in 0..3 {
            if r == rh {
                self.data[nxt].incomplete = false;
                break;
            }
            r += 1;
        }
        self.data[nxt].ref_progress = r;
        let target = if rh == h { r } else { ((r as i64 * h as i64 + rh as i64 - 1) / rh as i64) as i32 };
        while (y as i32) < target {
            for x in 0..w {
                let (nx, ny) = Self::map(a, b, x, y as i32);
                self.data[nxt].table[p] = (self.row_offset[ny as usize] + nx) as u32;
                if with_transitions {
                    let c = self.data[self.cur].table[p];
                    let cx = (c as i32) % w;
                    let cy = (c / w as u32) as i32;
                    let m = self.mult_offset;
                    let ix = (m - cx + nx) as usize;
                    let iy = (m - cy + ny) as usize;
                    for (k, t) in self.transitions.iter_mut().enumerate() {
                        let m = &self.mult[k];
                        t.table[p] = (self.row_offset[(m[iy] as i32 + cy) as usize] + m[ix] as i32 + cx) as u32;
                    }
                }
                p += 1;
            }
            y += 1;
        }
        self.data[nxt].progress = y as i32;
    }

    /// `CToleranceShift::AdjustTransitionIndex` (0x4b0ddddb).
    fn adjust_transition_index(&mut self, rng: &mut dyn Rand) -> bool {
        if !self.in_transition {
            return false;
        }
        match self.transition_mode {
            0 => {
                let n = self.transition_speed * 22;
                let c = self.transition_counter;
                self.transition_counter += 1;
                self.transition_index = if n < c {
                    22
                } else {
                    let t = self.transition_counter as f64 / n as f64 * 1.5707963705062866;
                    ftol(fsin(t).fmul(22.0)).max(0)
                };
            }
            1 => {
                let c = self.transition_counter;
                self.transition_counter += 1;
                if safe_mod(c, self.transition_speed) == 0 {
                    self.transition_index += 1;
                }
            }
            2 if safe_mod(rng.rand(), self.transition_speed) == 0 => self.transition_index += 1,
            _ => {}
        }
        let i = self.transition_index;
        if (0..22).contains(&i) && self.transitions[i as usize].allocated() {
            true
        } else {
            self.in_transition = false;
            false
        }
    }

    /// `CToleranceShift::SelectRandomShiftEffect` (0x4b0de41e).
    fn select_random_shift(&mut self, rng: &mut dyn Rand) -> Option<usize> {
        let n = self.children.len() as i32;
        if n == 0 {
            return None;
        }
        let mut tries = 100;
        let mut i;
        loop {
            i = rand_long(rng, 0, n - 1) as usize;
            if tries < 1 {
                break;
            }
            tries -= 1;
            if !self.children[i].base.selected {
                break;
            }
        }
        let c = &mut self.children[i];
        if c.base.selected {
            return None;
        }
        c.base.selected = true;
        c.randomize(rng);
        Some(i)
    }

    /// `CToleranceShift::UpdateTables` (0x4b0de476): returns the table to shift with.
    fn update_tables(&mut self, rd: &RenderData, rng: &mut dyn Rand) -> Slot {
        self.allow_transitions = !rd.plain_shift;
        self.ref_height = rd.height as i32;
        if !self.data[self.cur].allocated() {
            self.size_change(rng);
        }
        if !self.data[self.cur].incomplete || self.current.is_none() {
            if self.in_transition && self.adjust_transition_index(rng) {
                return Slot::Transition(self.transition_index as usize);
            }
            if self.next.is_some() && self.data[self.nxt].allocated() {
                if self.allow_transitions && !self.transitions[0].allocated() {
                    let (w, h) = (self.base.width, self.base.height);
                    for t in &mut self.transitions {
                        t.allocate(w, h);
                    }
                }
                self.build_next_table();
            }
        } else {
            self.complete_table(self.cur, self.current, self.current2);
        }
        Slot::Current
    }

    fn child_instant(&self, i: Option<usize>) -> bool {
        i.is_some_and(|i| self.children[i].instant)
    }
}

impl Effect for Shift {
    fn base(&self) -> &EffectBase {
        &self.base
    }

    fn base_mut(&mut self) -> &mut EffectBase {
        &mut self.base
    }

    /// `CToleranceShift::SizeChange` (0x4b0de5ba).
    fn size_change(&mut self, _rng: &mut dyn Rand) {
        self.build_multiplication_tables();
        let (w, h) = (self.base.width, self.base.height);
        for c in &mut self.children {
            c.set_size(w, h);
        }
        self.data[0].allocate(w, h);
        self.data[1].allocate(w, h);
        for t in &mut self.transitions {
            t.free();
        }
    }

    /// `CToleranceShift::Randomize` (0x4b0ddd7d): only starts a new shift once the
    /// next table is complete and no transition is running.
    fn randomize(&mut self, rng: &mut dyn Rand) {
        if !self.in_transition && !self.data[self.nxt].incomplete {
            self.force_randomize(0, rng);
        }
    }

    /// `CToleranceShift::ForceRandomize` (0x4b0de629).
    fn force_randomize(&mut self, arg: i32, rng: &mut dyn Rand) {
        self.in_transition = false;
        if arg != 0 && self.current.is_some() {
            // Re-randomize the current shift(s) in place.
            let a = self.current.unwrap();
            self.children[a].randomize(rng);
            if let Some(b) = self.current2 {
                self.children[b].randomize(rng);
            }
            let cur = self.cur;
            self.data[cur].incomplete = true;
            self.data[cur].progress = 0;
            self.data[cur].ref_progress = 0;
            self.complete_table(cur, self.current, self.current2);
            return;
        }
        if self.next.is_some() {
            // Promote the next shift (whose table was being built) to current.
            self.in_transition = self.allow_transitions;
            self.transition_index = 0;
            self.transition_counter = 0;
            if self.data[self.nxt].incomplete {
                self.in_transition = false;
                self.complete_table(self.nxt, self.next, self.next2);
            }
            self.transition_mode = rand_long_bias_low(rng, 0, 2, 3);
            self.transition_speed = if rng.rand() % 3 == 0 { rng.rand() % 15 + 1 } else { rng.rand() % 5 + 10 };
            if self.in_transition
                && (self.child_instant(self.current)
                    || self.child_instant(self.current2)
                    || self.child_instant(self.next)
                    || self.child_instant(self.next2))
            {
                self.transition_speed = 1;
            }
            core::mem::swap(&mut self.cur, &mut self.nxt);
            for i in [self.current, self.current2].into_iter().flatten() {
                self.children[i].base.selected = false;
            }
            self.current = self.next.take();
            self.current2 = self.next2.take();
        }
        if self.next.is_none() {
            let nxt = self.nxt;
            self.data[nxt].incomplete = true;
            self.data[nxt].progress = 0;
            self.data[nxt].ref_progress = 0;
            self.next = self.select_random_shift(rng);
            if rng.rand() % 5 == 0
                && let Some(a) = self.next
            {
                let b = self.select_random_shift(rng);
                if let Some(b) = b
                    && (!self.children[a].combinable || !self.children[b].combinable)
                {
                    self.children[b].base.selected = false;
                    self.next2 = None;
                } else {
                    self.next2 = b;
                }
            }
        }
        if self.current.is_none() {
            self.current = self.select_random_shift(rng);
            let cur = self.cur;
            self.data[cur].incomplete = true;
            self.data[cur].progress = 0;
            self.data[cur].ref_progress = 0;
        }
    }

    /// `CToleranceShift::NormalRender` (0x4b0de565).
    fn normal_render(&mut self, rd: &mut RenderData, rng: &mut dyn Rand) {
        if self.current.is_none() {
            self.force_randomize(0, rng);
        }
        let slot = self.update_tables(rd, rng);
        let data = match slot {
            Slot::Current => &self.data[self.cur],
            Slot::Transition(i) => &self.transitions[i],
        };
        perform_shift(&data.table, rd);
    }
}

/// `CToleranceShiftData::PerformShift` (0x4b0dd720).
pub fn perform_shift(table: &[u32], rd: &mut RenderData) {
    if table.is_empty() {
        return;
    }
    if let Some(h) = rd.hi.as_deref_mut() {
        return h.shift(table);
    }
    if rd.has_mmx && !rd.plain_shift {
        mmx_blur_shift(table, rd);
    } else {
        plain_blur_shift(table, rd);
    }
}

/// `(3 * ((l + u + d + r) >> 2) + c) >> 2` on each byte, as the MMX code computes it.
#[inline]
fn blur_px(l: u32, u: u32, d: u32, r: u32, c: u32) -> u32 {
    let mut out = 0;
    for s in [0, 8, 16, 24] {
        let ch = |v: u32| (v >> s) & 0xff;
        let avg = (ch(l) + ch(u) + ch(d) + ch(r)) >> 2;
        out |= (((avg * 3 + ch(c)) >> 2) & 0xff) << s;
    }
    out
}

/// The MMX/SSE path of `PerformShift` (both paths compute the same thing),
/// including its quirks: the first loop never advances its table pointer, so
/// rows 0–1 of the staging surface get `src[table[0]]`/`src[table[1]]`
/// alternately, and the shifted image lands two rows down in staging; the edge
/// rows use odd neighbours; the last pixel of the output is never written.
fn mmx_blur_shift(table: &[u32], rd: &mut RenderData) {
    rd.swap();
    let (w, h) = (rd.width, rd.height);
    let (surfaces, [front, back, third]) = rd.surfaces_mut();
    let [a, b, c] = surfaces;
    let mut slots = [Some(a.pixels_mut()), Some(b.pixels_mut()), Some(c.pixels_mut())];
    let g = slots[front].take().unwrap(); // staging
    let src = slots[back].take().unwrap();
    let t = slots[third].take().unwrap(); // output

    for k in 0..2 * w {
        g[k] = src[table[k & 1] as usize];
    }
    let n = (((h as i32 - 2) * w as i32) / 4) as usize * 4;
    for j in 0..n {
        g[2 * w + j] = src[table[j] as usize];
    }
    for j in 0..n {
        let i = w + j;
        t[i] = blur_px(g[i - 1], g[j], g[i + w], g[i + 1], g[i]);
    }
    // Top row: "up" is the last row; "left" is the pixel itself after the first.
    for x in 0..w {
        let l = if x == 0 { g[w - 1] } else { g[x] };
        t[x] = blur_px(l, g[(h - 1) * w + x], g[w + x], g[x + 1], g[x]);
    }
    // Bottom row, all but its last pixel: "down" is the first row.
    let last = (h - 1) * w;
    for x in 0..w - 1 {
        let l = if x == 0 { g[h * w - 1] } else { g[last + x] };
        t[last + x] = blur_px(l, g[last - w + x], g[x], g[last + x + 1], g[last + x]);
    }
    // Rotate: the output becomes front, staging becomes back, the source third.
    rd.set_slots(third, front, back);
}

/// `CToleranceShiftData::PerformNonMMXBlurShift` (0x4b0dd570), used without MMX.
fn plain_blur_shift(table: &[u32], rd: &mut RenderData) {
    rd.swap();
    let (w, h) = (rd.width, rd.height);
    if (w * h) % 4 != 0 {
        return; // asserts and bails out (leaving the surfaces swapped)
    }
    let (surfaces, [front, back, _]) = rd.surfaces_mut();
    let [a, b, c] = surfaces;
    let mut slots = [Some(a.pixels_mut()), Some(b.pixels_mut()), Some(c.pixels_mut())];
    let dst = slots[front].take().unwrap();
    let src = slots[back].take().unwrap();
    for (d, &i) in dst.iter_mut().zip(table) {
        *d = src[i as usize];
    }
    // After swapping back, `src` is the front (output) and `dst` the shifted image.
    for p in w..w + (h - 2) * w {
        let mut out = src[p] & 0xff00_0000; // only B, G, R are written
        for s in [0, 8, 16] {
            let ch = |v: u32| (v >> s) & 0xff;
            let avg = (ch(dst[p + w]) + ch(dst[p - 1]) + ch(dst[p + 1]) + ch(dst[p - w])) >> 2;
            out |= (((avg * 3 + ch(dst[p])) >> 2) & 0xff) << s;
        }
        src[p] = out;
    }
    // CToleranceSurface::DrawLine(0, y, w - 1, y, 0) leaves out the end point.
    src[..w - 1].fill(0);
    src[(h - 1) * w..(h - 1) * w + w - 1].fill(0);
    rd.swap();
}
