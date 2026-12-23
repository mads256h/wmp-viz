//! Music-like test input, the same on every platform: for benchmarks and golden tests
//! that cannot ship real captures.
//!
//! A 120 bpm pattern (kick, snare, hi-hat, a bass line, a chord pad, a lead that
//! sweeps), with a quiet bar and a silent stretch every 16 bars, as 44.1 kHz stereo
//! through WMP's own analysis ([`crate::live::LiveAnalyzer`]), one `TimedLevel` per
//! 30th of a second. Only `+ − × ÷` on `f32`/`f64` and integer noise: no `sin` from
//! the platform's maths library, so the samples (and so the levels) are bit-identical
//! everywhere.

use crate::live::LiveAnalyzer;
use crate::{PlayState, TimedLevel};

const RATE: u32 = 44_100;

/// `sin(2π·p)` for a phase `p` in turns, from a polynomial (portable, ~0.1% off).
fn sine(p: f64) -> f64 {
    let x = p - p.floor(); // 0..1
    // Bhaskara-style on each half: 16x(1-x) / (5 - 4x(1-x)) for x in 0..1 of a half turn.
    let (h, sign) = if x < 0.5 { (x * 2.0, 1.0) } else { (x * 2.0 - 1.0, -1.0) };
    let q = h * (1.0 - h);
    sign * 16.0 * q / (5.0 - 4.0 * q)
}

struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as f64 / (1u32 << 23) as f64 - 1.0
    }
}

/// `n` frames of levels, a 30th of a second apart, all playing.
pub fn levels(n: usize) -> Vec<TimedLevel> {
    levels_at(n, 30)
}

/// `n` frames of levels at `hz` frames a second, all playing: the same music.
/// At 30 they are [`levels`]' (the DMO's frames); at other rates each is the
/// newest window when its frame is due ([`LiveAnalyzer::set_fresh`], as smooth
/// motion gets them).
pub fn levels_at(n: usize, hz: u32) -> Vec<TimedLevel> {
    let mut live = LiveAnalyzer::new(RATE, 2).expect("16-bit stereo");
    live.set_fresh(hz != 30);
    let mut noise = Noise(0x1234_5678);
    let mut out = Vec::with_capacity(n);
    let mut buf = Vec::new();
    let beat = RATE as f64 / 2.0; // 120 bpm
    let bass = [55.0, 55.0, 65.41, 49.0];
    let chords = [[220.0, 261.63, 329.63], [196.0, 246.94, 293.66], [174.61, 220.0, 261.63], [196.0, 246.94, 311.13]];
    let (mut pb, mut pl) = (0.0f64, 0.0f64);
    let mut pc = [0.0f64; 3];
    let mut t = 0usize;
    for i in 0..n {
        // The samples up to the frame's time.
        let end = ((i as u64 + 1) * RATE as u64 / hz as u64) as usize;
        buf.resize((end - t) * 2, 0.0);
        for s in buf.chunks_mut(2) {
            let b = t as f64 / beat; // beats
            let bar = (b / 4.0) as usize;
            let in_beat = b - b.floor();
            let gain = match bar % 16 {
                15 => 0.0,
                14 => 0.25,
                _ => 1.0,
            };
            let ts = t as f64 / RATE as f64;
            // Kick on every beat: a falling tone.
            let kick = if in_beat < 0.25 {
                let e = 1.0 - in_beat * 4.0;
                e * e * sine((60.0 + 90.0 * e) * ts) * 0.9
            } else {
                0.0
            };
            // Snare on 2 and 4, hi-hat on the off-beats: noise bursts.
            let beat_no = b as usize % 4;
            let n0 = noise.next();
            let snare =
                if (beat_no == 1 || beat_no == 3) && in_beat < 0.2 { (1.0 - in_beat * 5.0) * n0 * 0.5 } else { 0.0 };
            let off = (b * 2.0) - (b * 2.0).floor();
            let hat = if off < 0.06 { (1.0 - off / 0.06) * noise.next() * 0.25 } else { 0.0 };
            // Bass, chord pad and a lead sweeping up over 8 bars.
            pb += bass[bar % 4] / RATE as f64;
            let bass_v = sine(pb) * 0.35;
            let mut pad = 0.0;
            for (k, f) in chords[bar % 4].iter().enumerate() {
                pc[k] += f / RATE as f64;
                pad += sine(pc[k]) * 0.08;
            }
            let sweep = (b / 32.0) - (b / 32.0).floor();
            pl += (440.0 + 3000.0 * sweep * sweep) / RATE as f64;
            let lead = sine(pl) * 0.12 * (1.0 - in_beat * 0.7);
            let mid = (kick + snare + bass_v) * gain;
            s[0] = ((mid + pad + hat * 0.6 + lead) * gain).clamp(-1.0, 1.0) as f32;
            s[1] = ((mid + pad * 0.8 + hat + lead * 0.4) * gain).clamp(-1.0, 1.0) as f32;
            t += 1;
        }
        live.push(&buf);
        out.push(live.levels(PlayState::Playing));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_is_close() {
        for i in 0..1000 {
            let p = i as f64 / 1000.0;
            assert!((sine(p) - (p * core::f64::consts::TAU).sin()).abs() < 0.002, "{p}");
        }
    }

    #[test]
    fn levels_move() {
        let l = levels(90);
        assert_eq!(l.len(), 90);
        let loud = l.iter().filter(|l| l.frequency[0].iter().any(|&v| v > 100)).count();
        let changing = l.windows(2).filter(|w| w[0].frequency != w[1].frequency).count();
        assert!(loud > 60 && changing > 80, "loud {loud}, changing {changing}");
    }
}
