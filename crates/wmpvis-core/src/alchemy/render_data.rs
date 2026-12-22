//! `CToleranceRenderData`: per-frame audio analysis and the surfaces effects draw into.
//! See `docs/re/alchemy-core.md` §2–3.

use super::hi::AlchemyHi;
use crate::{Surface, TimedLevel};

/// Where effects draw: the original's front surface, or enhanced mode's picture.
pub enum Target<'a> {
    Px(&'a mut Surface),
    Hi(&'a mut AlchemyHi),
}

const HISTORY: usize = 30;

pub struct RenderData {
    /// Effects get `SetSize` on the next frame (set at start and after reallocation).
    pub size_changed: bool,
    /// Freezes the cycle and step countdowns (debug key Space in the original).
    pub frozen: bool,
    pub frame_count: i32,
    pub strong_beat: bool,
    pub weak_beat: bool,
    pub frames_since_weak: i32,
    pub frames_since_strong: i32,
    /// This frame's bass level, roughly 0..1.3.
    pub level: f64,
    /// `level` minus its 30-frame average.
    pub level_minus_avg: f64,
    /// `+0x30`: makes Shift use its plain (non-MMX) path and disables shift
    /// transitions. Nothing in the binary ever sets it.
    pub plain_shift: bool,
    /// `+0x32`: CPU has MMX (CPUID), selects the effects' MMX code paths.
    pub has_mmx: bool,
    /// `+0x33`: CPU has SSE. The SSE paths found so far give the same results as
    /// the MMX ones.
    pub has_sse: bool,
    pub width: usize,
    pub height: usize,
    surfaces: [Surface; 3],
    front: usize,
    back: usize,
    third: usize,
    history: [f64; HISTORY],
    history_index: usize,
    /// `+0x08`: this frame's audio data (the original keeps a pointer).
    pub levels: Box<TimedLevel>,
    /// `+0x48`: (left, top, right, bottom), the part of the front surface to
    /// show, zoomed in. Cleared each frame and written by BassBounce. Only the
    /// DirectDraw `CToleranceSurface::Render` reads it, and nothing calls that,
    /// so in WMP9 it has no effect (`docs/re/alchemy-bassbounce.md`).
    pub zoom_rect: [i32; 4],
    /// Enhanced mode's picture (see `hi`); the effects still run at `width`×`height`.
    pub hi: Option<Box<AlchemyHi>>,
    /// The size Shift builds its tables for: the logical surface's when enhanced.
    pub shift_size: (usize, usize),
}

impl RenderData {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            size_changed: true,
            frozen: false,
            frame_count: 0,
            strong_beat: false,
            weak_beat: false,
            frames_since_weak: 0,
            frames_since_strong: 0,
            level: 0.0,
            level_minus_avg: 0.0,
            plain_shift: false,
            has_mmx: true,
            has_sse: true,
            width,
            height,
            surfaces: [0, 1, 2].map(|_| Surface::new(width, height)),
            front: 0,
            back: 1,
            third: 2,
            history: [0.0; HISTORY],
            history_index: 0,
            levels: Box::default(),
            zoom_rect: [0; 4],
            hi: None,
            shift_size: (width, height),
        }
    }

    /// The surface that gets displayed.
    pub fn front(&self) -> &Surface {
        &self.surfaces[self.front]
    }

    pub fn front_mut(&mut self) -> &mut Surface {
        &mut self.surfaces[self.front]
    }

    /// Where effects draw this frame.
    pub fn target(&mut self) -> Target<'_> {
        match &mut self.hi {
            Some(h) => Target::Hi(h),
            None => Target::Px(&mut self.surfaces[self.front]),
        }
    }

    pub fn back_mut(&mut self) -> &mut Surface {
        &mut self.surfaces[self.back]
    }

    pub fn third_mut(&mut self) -> &mut Surface {
        &mut self.surfaces[self.third]
    }

    /// `(front, back)` borrowed together, for effects that read one and write the other.
    pub fn front_back_mut(&mut self) -> (&mut Surface, &mut Surface) {
        let [a, b, c] = &mut self.surfaces;
        let mut slots = [Some(a), Some(b), Some(c)];
        (slots[self.front].take().unwrap(), slots[self.back].take().unwrap())
    }

    /// All three surfaces plus the indices of `[front, back, third]` in them.
    pub fn surfaces_mut(&mut self) -> (&mut [Surface; 3], [usize; 3]) {
        (&mut self.surfaces, [self.front, self.back, self.third])
    }

    /// Reassigns the roles of the surfaces (indices into `surfaces_mut`).
    pub(crate) fn set_slots(&mut self, front: usize, back: usize, third: usize) {
        debug_assert!(front != back && back != third && front != third);
        (self.front, self.back, self.third) = (front, back, third);
    }

    /// `CToleranceRenderData::Swap` (0x4b0dbae8): exchanges front and back.
    pub fn swap(&mut self) {
        core::mem::swap(&mut self.front, &mut self.back);
    }

    /// `CToleranceRenderData::SetLevels` (0x4b0dbd3b): bass level and beat detection.
    pub fn set_levels(&mut self, levels: &TimedLevel) {
        self.frame_count += 1;
        self.zoom_rect = [0; 4];
        (*self.levels).clone_from(levels);
        // (CMusicalChangeDetector::NextSample runs here; its result is discarded.)
        let f = &levels.frequency;
        let s = f[0][1] as i32 + f[0][3] as i32 + f[0][5] as i32 + f[1][2] as i32 + f[1][4] as i32 + f[1][6] as i32;
        let level = s as f64 * 0.0008333333333333334;
        self.level = level;
        self.history[self.history_index] = level;
        self.frames_since_weak += 1;
        self.frames_since_strong += 1;
        self.strong_beat = false;
        self.weak_beat = false;
        self.history_index = (self.history_index + 1) % HISTORY;
        let mut sum = 0.0;
        for h in self.history {
            sum += h;
        }
        let avg = sum * 0.03333333333333333;
        self.level_minus_avg = level - avg;
        if self.frames_since_weak > 9 && level > avg * (1.1f32 as f64) {
            self.frames_since_weak = 0;
            self.weak_beat = true;
            if level > 0.9 && level > avg * (1.2f32 as f64) && self.frames_since_strong > 20 {
                self.frames_since_strong = 0;
                self.strong_beat = true;
            }
        }
    }
}
