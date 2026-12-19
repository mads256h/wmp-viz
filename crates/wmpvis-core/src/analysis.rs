//! Turns PCM audio into [`TimedLevel`]s for hosts that capture audio themselves
//! (the native app; later the web page).
//!
//! This is the algorithm of the Web Audio `AnalyserNode` with `fftSize = 2048`,
//! `smoothingTimeConstant = 0` and the default -100..-30 dB range, so the native
//! app sees the same data as the web page does. It is **not** yet WMP's own
//! analysis (that lives in wmp.dll and is still to be reverse engineered); see
//! `PLAN.md`, M5 "audio calibration". Visual output depends on it, but it is not
//! part of the pixel-exact contract: the reference harness feeds recorded levels.

use crate::audio::{SA_BUFFER_SIZE, TimedLevel};

/// Samples per channel that [`Analyser::analyse`] reads.
pub const FFT_SIZE: usize = 2 * SA_BUFFER_SIZE;

const MIN_DB: f64 = -100.0;
const MAX_DB: f64 = -30.0;

pub struct Analyser {
    window: Vec<f64>,
    cos: Vec<f64>,
    sin: Vec<f64>,
    re: Vec<f64>,
    im: Vec<f64>,
}

impl Default for Analyser {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyser {
    pub fn new() -> Self {
        let n = FFT_SIZE as f64;
        let tau = core::f64::consts::TAU;
        // Blackman window, alpha = 0.16 (the AnalyserNode's).
        let window = (0..FFT_SIZE)
            .map(|i| {
                let x = i as f64 / n;
                0.42 - 0.5 * (tau * x).cos() + 0.08 * (2.0 * tau * x).cos()
            })
            .collect();
        let half = FFT_SIZE / 2;
        Self {
            window,
            cos: (0..half).map(|k| (tau * k as f64 / n).cos()).collect(),
            sin: (0..half).map(|k| -(tau * k as f64 / n).sin()).collect(),
            re: vec![0.0; FFT_SIZE],
            im: vec![0.0; FFT_SIZE],
        }
    }

    /// Fills `out.frequency` and `out.waveform` from the latest [`FFT_SIZE`]
    /// samples of each channel (oldest first, nominally in -1..=1).
    pub fn analyse(&mut self, channels: [&[f32]; 2], out: &mut TimedLevel) {
        for (ch, samples) in channels.into_iter().enumerate() {
            assert_eq!(samples.len(), FFT_SIZE);
            // getByteTimeDomainData: 128 * (1 + x), truncated and clamped. Like the
            // web page, the waveform is the first half of the window.
            for (o, &s) in out.waveform[ch].iter_mut().zip(samples) {
                *o = (128.0 * (1.0 + s as f64)).clamp(0.0, 255.0) as u8;
            }
            for ((re, &s), &w) in self.re.iter_mut().zip(samples).zip(&self.window) {
                *re = s as f64 * w;
            }
            self.im.fill(0.0);
            self.fft();
            // getByteFrequencyData: |X[k]| / N in dB, mapped linearly from
            // MIN_DB..MAX_DB to 0..255.
            let scale = 255.0 / (MAX_DB - MIN_DB);
            for (k, o) in out.frequency[ch].iter_mut().enumerate() {
                let mag = (self.re[k] * self.re[k] + self.im[k] * self.im[k]).sqrt() / FFT_SIZE as f64;
                let db = 20.0 * mag.log10();
                *o = (scale * (db - MIN_DB)).clamp(0.0, 255.0) as u8;
            }
        }
    }

    /// In-place iterative radix-2 FFT of `re` + i `im`.
    fn fft(&mut self) {
        let n = FFT_SIZE;
        let bits = n.trailing_zeros();
        for i in 0..n {
            let j = i.reverse_bits() >> (usize::BITS - bits);
            if j > i {
                self.re.swap(i, j);
                self.im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let step = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..len / 2 {
                    let (wr, wi) = (self.cos[k * step], self.sin[k * step]);
                    let (a, b) = (start + k, start + k + len / 2);
                    let tr = self.re[b] * wr - self.im[b] * wi;
                    let ti = self.re[b] * wi + self.im[b] * wr;
                    self.re[b] = self.re[a] - tr;
                    self.im[b] = self.im[a] - ti;
                    self.re[a] += tr;
                    self.im[a] += ti;
                }
            }
            len *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence() {
        let mut a = Analyser::new();
        let mut t = TimedLevel::default();
        let z = vec![0.0f32; FFT_SIZE];
        a.analyse([&z, &z], &mut t);
        assert!(t.frequency.iter().flatten().all(|&v| v == 0));
        assert!(t.waveform.iter().flatten().all(|&v| v == 128));
    }

    #[test]
    fn sine_peaks_in_its_bin() {
        // A full-scale sine exactly on bin 100: Blackman main lobe peak = 0.42 / 2
        // → -13.6 dB, far above MAX_DB, so 255; distant bins stay at 0.
        let mut a = Analyser::new();
        let mut t = TimedLevel::default();
        let s: Vec<f32> =
            (0..FFT_SIZE).map(|i| (core::f64::consts::TAU * 100.0 * i as f64 / FFT_SIZE as f64).sin() as f32).collect();
        let z = vec![0.0f32; FFT_SIZE];
        a.analyse([&s, &z], &mut t);
        assert_eq!(t.frequency[0][100], 255);
        assert_eq!(t.frequency[0][500], 0);
        assert!(t.frequency[1].iter().all(|&v| v == 0));
        let (lo, hi) = (t.waveform[0].iter().min().unwrap(), t.waveform[0].iter().max().unwrap());
        assert!(*lo <= 1 && *hi >= 254, "{lo} {hi}");
    }
}
