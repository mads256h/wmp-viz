//! Alchemy (`mpvis.dll`, internal name "Tolerance").
//! Reverse-engineering notes: `docs/re/alchemy-core.md`.

pub mod atomballs;
pub mod bassbounce;
pub mod effect;
pub mod effects;
pub mod hi;
pub mod random;
pub mod render_data;
pub mod schedule;
pub mod shift;
pub mod shift_effects;
pub mod superstar;
pub mod wave;
pub mod wonderwave;

use crate::pace::Pace;
use crate::wmp::hires::Hi;
use crate::{MsvcRand, PlayState, Rand, Surface, TimedLevel, Visualization};
use effect::Effect;
use hi::AlchemyHi;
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
    enhanced: bool,
    window: (usize, usize),
    /// Enhanced mode records its passes for the GPU (`record`).
    record: bool,
    /// Smooth motion ([`Visualization::set_step`]).
    pace: Pace,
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
        Self {
            rng,
            render_data,
            effects,
            schedule: Schedule::standard(),
            enhanced: false,
            window: (0, 0),
            record: false,
            pace: Pace::default(),
        }
    }

    /// Enhanced: a native picture for the window, Shift's tables for the logical
    /// surface (the effects get their sizes again next frame); else the original's.
    fn update_mode(&mut self) {
        let rd = &mut self.render_data;
        let (rw, rh) = (rd.width as i32, rd.height as i32);
        let (ww, wh) = self.window;
        let want = (self.enhanced && ww > 0 && wh > 0).then(|| Hi::fit(ww as i32, wh as i32, (rw, rh)));
        let have = rd.hi.as_ref().map(|h| (h.hi, h.rec.is_some()));
        if want.map(|w| (w.2, self.record)) == have {
            return;
        }
        match want {
            Some((lw, lh, hi)) => {
                rd.hi = Some(Box::new(AlchemyHi::new(hi, lw, lh, self.record)));
                rd.shift_size = (lw as usize, lh as usize);
            }
            None => {
                rd.hi = None;
                rd.shift_size = (rd.width, rd.height);
            }
        }
        rd.size_changed = true;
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
        self.update_mode();
        if levels.state != PlayState::Playing {
            return;
        }
        // Smooth motion: the original's frames once a frame of time, the picture
        // shown flowing on between them (`hi`).
        let smooth = self.enhanced && self.pace.smooth();
        let frames = if smooth { self.pace.tick() } else { 1 };
        for _ in 0..frames {
            if let Some(h) = self.render_data.hi.as_deref_mut() {
                h.begin_frame();
            }
            self.render_data.set_levels(levels);
            self.schedule.render(&mut self.effects, &mut self.render_data, &mut self.rng);
            self.render_data.size_changed = false;
        }
        if let Some(h) = self.render_data.hi.as_deref_mut() {
            h.set_view(if smooth { self.pace.frac() } else { 0.0 });
            h.present();
        }
    }

    fn set_recording(&mut self, on: bool) -> bool {
        self.record = on;
        true
    }

    fn take_script(&mut self) -> Option<crate::record::Script> {
        self.render_data.hi.as_mut().and_then(|h| h.rec.as_mut()).map(|r| r.take())
    }

    fn frame(&self) -> &Surface {
        match &self.render_data.hi {
            Some(h) => &h.out,
            None => self.render_data.front(),
        }
    }

    fn zoom_rect(&self) -> Option<[i32; 4]> {
        let rd = &self.render_data;
        let [l, t, r, b] = rd.zoom_rect;
        if !(l < r && t < b) {
            return None;
        }
        // Enhanced: the same share of the native picture, about its centre.
        Some(match &rd.hi {
            Some(h) => {
                let (sx, sy) = (h.hi.nw as f64 / rd.width as f64, h.hi.nh as f64 / rd.height as f64);
                let s = sx.min(sy);
                let (cx, cy) = (h.hi.nw as f64 * 0.5, h.hi.nh as f64 * 0.5);
                let (hw, hh) = ((r - l) as f64 * 0.5 * s, (b - t) as f64 * 0.5 * s);
                let (hw, hh) =
                    (hw * h.hi.nw as f64 / (rd.width as f64 * s), hh * h.hi.nh as f64 / (rd.height as f64 * s));
                [(cx - hw) as i32, (cy - hh) as i32, (cx + hw) as i32, (cy + hh) as i32]
            }
            None => [l, t, r, b],
        })
    }

    fn resize(&mut self, width: usize, height: usize) {
        self.window = (width, height);
    }

    /// Enhanced Alchemy: see `hi`. The picture is made again (black) when the mode
    /// or, enhanced, the window's size changes.
    fn set_enhanced(&mut self, on: bool) -> bool {
        self.enhanced = on;
        true
    }

    fn enhanced(&self) -> bool {
        self.enhanced
    }

    fn set_step(&mut self, step: f64) -> bool {
        self.pace.set(step);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Enhanced mode makes the original's `rand()` calls frame by frame, so the
    /// schedule picks the same effects and colours whatever the window's shape (its
    /// Shift tables, built for a taller surface, complete at the same frames).
    #[test]
    fn enhanced_keeps_the_rand_stream() {
        let mut orig = Alchemy::new(77);
        let mut enh = [(480, 270), (300, 540)].map(|(w, h)| {
            let mut a = Alchemy::new(77);
            a.resize(w, h);
            a.set_enhanced(true);
            a
        });
        let mut lv = TimedLevel { state: PlayState::Playing, ..Default::default() };
        let mut r = MsvcRand::with_seed(5);
        for f in 0..2500 {
            for c in 0..2 {
                for i in 0..1024 {
                    let loud = (f / 40) % 3;
                    lv.frequency[c][i] = ((r.rand() % 256) as u8 >> (i / 128)) >> (2 - loud.min(2));
                    lv.waveform[c][i] = (128 + r.rand() % 120 - 60) as u8;
                }
            }
            orig.render(&lv);
            for a in &mut enh {
                a.render(&lv);
                assert_eq!(orig.rng().state(), a.rng().state(), "{:?}, frame {f}", a.window);
            }
        }
    }
}
