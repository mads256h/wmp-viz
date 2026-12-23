//! Smooth motion (enhanced mode only): renders that advance a fraction of the
//! original's frame (1/30 s), so a host can render at the display's rate without
//! anything moving faster ([`crate::Visualization::set_step`]).
//!
//! The original steps everything once a frame: speeds are per frame, decays are
//! factors per frame, and events (a new row, a new trail slot, a random jitter)
//! happen once a frame. With a step `s`, speeds become `v·s`, per-frame factors
//! `k^s`, and events happen when the renders' steps add up to a whole frame. At
//! `s` = 1 every helper here gives back the original's value exactly.

/// A visualization's pace: the step of each render, and the time since the last
/// whole frame.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    step: f64,
    acc: f64,
}

impl Default for Pace {
    fn default() -> Self {
        Self { step: 1.0, acc: 0.0 }
    }
}

impl Pace {
    /// The step of each render, in original frames: (0, 1]; anything else is 1.
    pub fn set(&mut self, step: f64) {
        self.step = if step > 0.0 && step < 1.0 { step } else { 1.0 };
        self.acc = 0.0;
    }

    pub fn step(&self) -> f64 {
        self.step
    }

    /// Whether renders are less than a whole frame.
    pub fn smooth(&self) -> bool {
        self.step < 1.0
    }

    /// One render's time: how many whole frames it completes (always 1 at step 1).
    pub fn tick(&mut self) -> u32 {
        self.acc += self.step;
        // (Steps such as 1/5 add up to 0.999… in floating point: still a frame.)
        let n = (self.acc + 1e-9).floor();
        self.acc = (self.acc - n).max(0.0);
        n as u32
    }

    /// How far into the current frame the renders are, 0..1.
    pub fn frac(&self) -> f64 {
        self.acc
    }

    /// A factor per original frame over one render: `k^step`.
    pub fn per(&self, k: f64) -> f64 {
        if self.step == 1.0 { k } else { k.powf(self.step) }
    }

    /// An amount per original frame over one render: `v·step`.
    pub fn of(&self, v: f64) -> f64 {
        v * self.step
    }
}

/// A host's side of smooth motion: given when each frame is shown (at the
/// display's refresh, with vsync), how many renders it takes and of what step.
///
/// The step is 30 / the rate frames are shown at, measured (the median interval
/// over the last second's frames), so a machine that cannot keep up with its
/// display gets a larger step rather than falling behind. Renders keep up with
/// the time that has passed: usually one a frame, two after a missed refresh, none
/// if a frame came early; after a stall (a quarter of a second) the time is dropped
/// rather than caught up.
#[derive(Clone, Debug)]
pub struct Pacer {
    step: f64,
    /// Original frames' time not yet rendered.
    owed: f64,
    last: Option<f64>,
    intervals: Vec<f64>,
}

impl Pacer {
    /// The longest step: the original's rate.
    pub const MAX_STEP: f64 = 1.0;
    /// The shortest: 360 frames a second.
    pub const MIN_STEP: f64 = 30.0 / 360.0;

    /// Starting from a display of `hz` (the host's guess, such as the monitor's
    /// refresh rate).
    pub fn new(hz: f64) -> Self {
        Self { step: Self::step_for(hz), owed: 0.0, last: None, intervals: Vec::with_capacity(400) }
    }

    fn step_for(hz: f64) -> f64 {
        if hz.is_finite() && hz > 0.0 { (30.0 / hz).clamp(Self::MIN_STEP, Self::MAX_STEP) } else { Self::MAX_STEP }
    }

    pub fn step(&self) -> f64 {
        self.step
    }

    /// The rate the step is for (frames a second).
    pub fn rate(&self) -> f64 {
        30.0 / self.step
    }

    /// A frame shown at `now` (seconds, any origin): the renders to do for it, and
    /// the new step if it changed (pass it to [`crate::Visualization::set_step`]
    /// before rendering).
    pub fn frame(&mut self, now: f64) -> (u32, Option<f64>) {
        let Some(last) = self.last.replace(now) else {
            return (1, None);
        };
        let dt = now - last;
        if !(0.0..0.25).contains(&dt) {
            self.owed = 0.0;
            return (1, None);
        }
        self.owed += dt * 30.0;
        let mut changed = None;
        self.intervals.push(dt);
        if self.intervals.iter().sum::<f64>() >= 1.0 {
            let mut v = std::mem::take(&mut self.intervals);
            v.sort_by(f64::total_cmp);
            let step = Self::step_for(1.0 / v[v.len() / 2]);
            // Only a clear change: rates measured on a steady display wobble.
            if (step - self.step).abs() > 0.05 * self.step {
                self.step = step;
                changed = Some(step);
            }
            v.clear();
            self.intervals = v;
        }
        let n = (self.owed / self.step + 0.5).floor().clamp(0.0, 3.0);
        self.owed = (self.owed - n * self.step).clamp(-self.step, 2.0 * self.step);
        (n as u32, changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_frames_add_up() {
        let mut p = Pace::default();
        assert_eq!((0..10).map(|_| p.tick()).sum::<u32>(), 10);
        p.set(30.0 / 144.0);
        let n: u32 = (0..144 * 10).map(|_| p.tick()).sum();
        assert!((299..=300).contains(&n), "{n}");
        assert_eq!(p.per(0.5), 0.5f64.powf(30.0 / 144.0));
        p.set(2.0);
        assert_eq!(p.step(), 1.0);
    }

    /// Renders keep to the time: steady 144 Hz, a 60 Hz display measured, missed
    /// refreshes, and a machine that manages only 50 of its 144.
    #[test]
    fn the_pacer_keeps_time() {
        let run = |p: &mut Pacer, hz: f64, secs: f64, t0: f64| {
            let mut time = 0.0;
            let mut t = t0;
            while t < t0 + secs {
                let (n, _) = p.frame(t);
                time += n as f64 * p.step();
                t += 1.0 / hz;
            }
            (time, t)
        };
        let mut p = Pacer::new(144.0);
        let (time, t) = run(&mut p, 144.0, 10.0, 0.0);
        assert!((time / 300.0 - 1.0).abs() < 0.01, "{time}");
        assert!((p.rate() - 144.0).abs() < 1.0);
        // The guess was wrong: the display is 60 Hz.
        let (time, _) = run(&mut p, 60.0, 10.0, t);
        assert!((time / 300.0 - 1.0).abs() < 0.02, "{time}");
        assert!((p.rate() - 60.0).abs() < 1.0, "{}", p.rate());
        let mut p = Pacer::new(144.0);
        let (time, _) = run(&mut p, 50.0, 10.0, 0.0);
        assert!((time / 300.0 - 1.0).abs() < 0.02, "{time}");
        assert!((p.rate() - 50.0).abs() < 1.0, "{}", p.rate());
    }
}
