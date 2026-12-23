//! Feeding WMP's own analysis ([`crate::sa`]) from live audio, for hosts that capture
//! what is playing (the native app; later the web page).
//!
//! In WMP the Spectrum Analyzer DMO sat in the playback chain: it saw the decoded
//! stream (usually 16-bit PCM) ahead of the speakers, and the visualization host asked
//! it for the frame at the playback clock. A capture host sees the audio only once it
//! is being played, so it cannot look ahead. [`LiveAnalyzer`] plays the DMO's part
//! with what it has:
//! - the samples become 16-bit PCM, as a decoder would have handed them over;
//! - they go in as buffers of exactly one hop (`rate / 30` sample frames): a whole
//!   number of hops, so a frame comes every hop with a contiguous window, as with
//!   WMP's usual 100 ms buffers but with a third of the delay;
//! - the clock reads the newest window's start, so `GetTimedLevel` returns the
//!   newest finished frame, and holds still while no audio arrives.
//!
//! The analysis itself is the DMO's, bit for bit. What differs from WMP is only when a
//! frame is shown: one window (46 ms at 44.1 kHz) plus up to a hop later than WMP
//! would have. WMP's player left the latency at 0, so its window started 0 to one hop
//! after the sound being heard (traced in a real WMP9: docs/re/wmp-spectrum.md).

use crate::sa::{Clock, FormatError, SpectrumAnalyzer, WINDOW};
use crate::{PlayState, TimedLevel};

pub struct LiveAnalyzer {
    sa: SpectrumAnalyzer,
    channels: usize,
    /// One hop of 16-bit PCM, filling.
    buf: Vec<u8>,
    hop_bytes: usize,
    /// Sample frames handed to the DMO so far.
    fed: u64,
    /// `GetTimedLevel`'s flag. WMP passed `EFFECT_VARIABLEFREQSTEP`, which no WMP9
    /// visualization declares, so all of them got spectrum B (false).
    pub variable_freq_step: bool,
}

impl LiveAnalyzer {
    /// Audio at `rate` Hz with one or two channels.
    pub fn new(rate: u32, channels: u16) -> Result<Self, FormatError> {
        let sa = SpectrumAnalyzer::new(rate, channels, 16)?;
        let hop_bytes = (rate / 30) as usize * sa.block_align();
        Ok(Self {
            sa,
            channels: channels as usize,
            buf: Vec::with_capacity(hop_bytes),
            hop_bytes,
            fed: 0,
            variable_freq_step: false,
        })
    }

    pub fn rate(&self) -> u32 {
        self.sa.rate()
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// The centre frequency of spectrum bin `bin` in the levels: spectrum B is FFT bin
    /// `skip + 1 + bin` (`skip` counts bins up to 20 Hz, 2 at 44.1 kHz), spectrum A
    /// is resampled to 44.1 kHz bins starting at bin 2.
    pub fn bin_hz(&self, bin: usize) -> f64 {
        let step = self.sa.rate() as f64 / 2048.0;
        if self.variable_freq_step {
            return (bin + 2) as f64 * 44_100.0 / 2048.0;
        }
        // The DMO's loop (0x4b72212c): start at 1, count additions of `step` until >= 20.
        let (mut skip, mut f) = (1, 0.0);
        while f < 20.0 && skip < 0x400 {
            f += step;
            skip += 1;
        }
        (skip + 1 + bin) as f64 * step
    }

    /// Interleaved samples in -1..1 (a whole number of sample frames). Each completed
    /// hop goes through the DMO at once.
    pub fn push(&mut self, samples: &[f32]) {
        for &s in samples {
            let v = (s * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
            self.buf.extend_from_slice(&v.to_le_bytes());
            if self.buf.len() == self.hop_bytes {
                let start = self.time(self.fed);
                self.fed += (self.hop_bytes / self.sa.block_align()) as u64;
                let clock = self.clock_time();
                self.sa.push(&self.buf, start, Some(clock));
                self.buf.clear();
            }
        }
    }

    /// The levels the visualization host would pass to `Render` now: the newest
    /// frame while `state` is playing or paused, silence when stopped.
    pub fn levels(&mut self, state: PlayState) -> TimedLevel {
        let state = match state {
            PlayState::Stopped => 0,
            PlayState::Paused => 1,
            PlayState::Playing => 2,
        };
        let clock = Clock { time: self.clock_time(), state };
        self.sa.host_levels(self.variable_freq_step, Some(clock))
    }

    /// 100 ns units, as the DMO's timestamps (`n · 10⁷ / rate`, truncated).
    fn time(&self, frames: u64) -> i64 {
        (frames as i64 * 10_000_000) / self.sa.rate() as i64
    }

    /// The start of the newest complete window.
    fn clock_time(&self) -> i64 {
        self.time(self.fed.saturating_sub(WINDOW as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One-hop buffers give a frame per hop, each the newest window.
    #[test]
    fn a_frame_per_hop() {
        for rate in [44_100u32, 48_000, 22_050] {
            let mut live = LiveAnalyzer::new(rate, 2).unwrap();
            let hop = (rate / 30) as usize;
            let mut stamps = Vec::new();
            for k in 0..40 {
                // A different tone every hop, so frames differ.
                let f = 200.0 + 37.0 * k as f32;
                let samples: Vec<f32> = (0..hop * 2)
                    .map(|i| {
                        let t = ((k * hop) + i / 2) as f32 / rate as f32;
                        0.5 * (std::f32::consts::TAU * f * t).sin()
                    })
                    .collect();
                live.push(&samples);
                let l = live.levels(PlayState::Playing);
                stamps.push(l.time_stamp);
            }
            // From the first full window on, every hop brings the frame whose window
            // ends at the newest sample.
            let first = stamps.iter().position(|&t| t > 0).unwrap();
            // (The DMO's timestamps truncate at other points than `time`: within a tick.)
            for (k, w) in stamps.windows(2).enumerate().skip(first + 2) {
                let fed = (k as u64 + 2) * hop as u64;
                assert!((w[1] - live.time(fed - WINDOW as u64)).abs() <= 1, "rate {rate}, hop {k}: {}", w[1]);
                assert!((w[1] - w[0] - live.time(hop as u64)).abs() <= 1, "rate {rate}, hop {k}");
            }
        }
    }

    #[test]
    fn bin_frequencies() {
        let mut live = LiveAnalyzer::new(44_100, 2).unwrap();
        assert_eq!(live.bin_hz(0), 3.0 * 44_100.0 / 2048.0);
        live.variable_freq_step = true;
        assert_eq!(live.bin_hz(0), 2.0 * 44_100.0 / 2048.0);
    }

    #[test]
    fn stopped_is_silence() {
        let mut live = LiveAnalyzer::new(44_100, 1).unwrap();
        live.push(&vec![0.25; 44_100]);
        let l = live.levels(PlayState::Stopped);
        assert_eq!(l.state, PlayState::Stopped);
        assert!(l.waveform.iter().flatten().all(|&v| v == 0x80));
        assert_eq!(live.levels(PlayState::Paused).state, PlayState::Paused);
    }
}
