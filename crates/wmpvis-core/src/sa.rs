//! WMP9's own audio analysis: the "WMPlayer Spectrum Analyzer DMO" in wmp.dll,
//! ported bit for bit. See `docs/re/wmp-spectrum.md`.
//!
//! The DMO sits in the audio path. Every time it has a full 2048-sample window it
//! makes a frame: two 1024-byte spectra and the window's first 1024 waveform bytes
//! per channel, and a timestamp. The visualization host later picks the frame that
//! matches the playback clock. [`SpectrumAnalyzer::process`] takes the same input
//! buffers the DMO would (interleaved PCM plus the buffer's start time) and returns
//! the same frames, quirks included:
//! - the window is multiplied in place, so the samples carried into the next frame
//!   are windowed twice;
//! - after a frame the next fill reads from `start + hop`, which duplicates samples
//!   in the second frame, and a hop that runs past the end of a buffer restarts the
//!   window, so frame spacing depends on the buffer size;
//! - the resampling of non-44.1 kHz spectra reads past bin 1023 into the raw FFT.
//!
//! Floating point follows the original's x87 code at 53-bit precision: values kept
//! in registers are `f64` here, and every store to a `float` is an `as f32`.

use std::collections::VecDeque;

use crate::audio::{PlayState, TimedLevel};
use crate::x87::{fcos, fsin};

/// Window length, samples per channel.
pub const WINDOW: usize = 2048;
/// Bytes per spectrum or waveform channel.
pub const BINS: usize = 1024;

/// One analysis frame, as the DMO stores it.
#[derive(Clone)]
pub struct Frame {
    /// Start time, 100 ns units.
    pub time: i64,
    /// Spectrum resampled to 44.1 kHz bin spacing (21.53 Hz), from about 43 Hz.
    /// `GetTimedLevel` returns this when its flag is non-zero.
    pub spectrum_a: [[u8; BINS]; 2],
    /// The window's first 1024 samples' top bytes, offset binary (128 = silence).
    pub waveform: [[u8; BINS]; 2],
    /// Spectrum at the audio's own bin spacing (`rate/2048`), from just above 20 Hz.
    /// `GetTimedLevel` returns this when its flag is 0.
    pub spectrum_b: [[u8; BINS]; 2],
}

impl Default for Frame {
    fn default() -> Self {
        Frame { time: 0, spectrum_a: [[0; BINS]; 2], waveform: [[0; BINS]; 2], spectrum_b: [[0; BINS]; 2] }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatError {
    /// Only 1 or 2 channels: the DMO analyses at most two and then misreads the rest.
    Channels,
    /// 8 or 16 bits. Wider audio takes a double-precision path not yet ported.
    Bits,
    Rate,
}

pub struct SpectrumAnalyzer {
    rate: u32,
    channels: usize,
    bytes: usize,
    /// Sample windows (+0xa0), as floats.
    window: [Vec<f32>; 2],
    /// Waveform bytes (+0xac).
    wave: [Vec<u8>; 2],
    /// Samples in the windows (+0xa8).
    count: usize,
    /// Samples to skip at the start of the next buffer (+0x10ac).
    pending: usize,
    /// Running timestamp (+0x10c8).
    time: i64,
    fft: Fft,
    /// FFT output / power spectrum (+0x10b8), 2048 floats.
    buf: Vec<f32>,
    /// Resampling scratch (+0x10bc), 1024 floats.
    resampled: Vec<f32>,
    db: DbTables,
    /// Finished frames (+0x58 list), oldest first.
    queue: VecDeque<Frame>,
    /// Latency, 100 ns units (+0x38).
    latency: i64,
    /// Clock time seen by the last `ProcessOutput` (+0x10d0).
    last_clock: i64,
}

/// What the playback clock (DMO +0x1138) reports: `GetTime` and `GetState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    /// 100 ns units.
    pub time: i64,
    /// 0 stopped, 1 paused, 2 playing.
    pub state: i32,
}

/// The `TimedLevel` that `GetTimedLevel` writes, with the state as the raw value.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RawLevels {
    pub frequency: [[u8; BINS]; 2],
    pub waveform: [[u8; BINS]; 2],
    pub state: i32,
    pub time_stamp: i64,
}

/// `E_POINTER`, which `GetTimedLevel` returns when it has no frame at all.
pub const E_POINTER: i32 = 0x80004003u32 as i32;

impl SpectrumAnalyzer {
    /// `SetInputType` with PCM of this format (and `AllocateStreamingResources`).
    pub fn new(rate: u32, channels: u16, bits: u16) -> Result<Self, FormatError> {
        if !(1..=2).contains(&channels) {
            return Err(FormatError::Channels);
        }
        if bits != 8 && bits != 16 {
            return Err(FormatError::Bits);
        }
        if rate < 30 {
            return Err(FormatError::Rate);
        }
        Ok(SpectrumAnalyzer {
            rate,
            channels: channels as usize,
            bytes: bits as usize / 8,
            window: [vec![0.0; WINDOW], vec![0.0; WINDOW]],
            wave: [vec![0; WINDOW], vec![0; WINDOW]],
            count: 0,
            pending: 0,
            time: 0,
            fft: Fft::new(WINDOW),
            buf: vec![0.0; WINDOW],
            resampled: vec![0.0; BINS],
            db: DbTables::new(),
            queue: VecDeque::new(),
            latency: 0,
            last_clock: 0,
        })
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Bytes per sample frame (all channels).
    pub fn block_align(&self) -> usize {
        self.bytes * self.channels
    }

    /// One input buffer, as `ProcessInput` + `ProcessOutput` see it: interleaved PCM
    /// (a whole number of sample frames) and the buffer's start time in 100 ns units.
    /// Calls `emit` for each finished frame.
    pub fn process(&mut self, pcm: &[u8], start_time: i64, mut emit: impl FnMut(&Frame)) {
        let mut frame = Frame::default();
        self.time = start_time;
        self.analyse(pcm, &mut frame, &mut emit);
    }

    /// The frame of one whole window of 16-bit samples, oldest first (one slice
    /// per channel, `WINDOW` long), starting at `time`: the frame the DMO emits for
    /// that window once running (its windowing quirk included: the samples it
    /// carries over from the previous window were windowed there already). Not part
    /// of the DMO: it is for frames at any moment (smooth motion,
    /// [`crate::live::LiveAnalyzer::set_fresh`]). Use a separate analyzer from the one
    /// fed by [`push`](Self::push): this one's windows are overwritten.
    pub fn frame_of(&mut self, samples: [&[i16]; 2], time: i64, frame: &mut Frame) {
        frame.time = time;
        let hop = self.rate as usize / 30;
        for (ch, src) in samples.iter().enumerate().take(self.channels) {
            let src = &src[..WINDOW];
            for (i, &v) in src.iter().enumerate() {
                let mut x = v as f32;
                if i + hop < WINDOW {
                    x *= self.fft.window[i + hop];
                }
                self.window[ch][i] = x;
                self.wave[ch][i] = ((v as u16 >> 8) as u8).wrapping_sub(0x80);
            }
            self.spectrum(ch, frame);
            frame.waveform[ch].copy_from_slice(&self.wave[ch][..BINS]);
        }
    }

    /// `IWMPSpectrumAnalyzer` method 1 (0x4b7e1b4e): latency in ms, 0..=1000.
    pub fn set_latency_ms(&mut self, ms: i32) -> bool {
        if !(0..=1000).contains(&ms) {
            return false;
        }
        self.latency = ms as i64 * 10_000;
        true
    }

    /// Frames waiting to be fetched.
    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    /// `ProcessInput` + `ProcessOutput` of one buffer, keeping the frames for
    /// [`get_timed_level`](Self::get_timed_level). `clock` is the clock's time when
    /// the DMO has a clock (`None` without one).
    pub fn push(&mut self, pcm: &[u8], start_time: i64, clock: Option<i64>) {
        let mut queue = std::mem::take(&mut self.queue);
        self.process(pcm, start_time, |f| queue.push_back(f.clone()));
        self.queue = queue;
        // Then ProcessOutput trims the list (inline without a clock, 0x4b722d20 with one).
        let now = clock.unwrap_or(0);
        let discontinuity = self.last_clock > now;
        self.last_clock = now;
        let threshold = now + self.latency;
        while let Some(head) = self.queue.front() {
            if (head.time >= threshold && !discontinuity) || self.queue.len() == 1 {
                break;
            }
            self.queue.pop_front();
        }
    }

    /// `IWMPSpectrumAnalyzer::GetTimedLevel` (0x4b723391). `variable_freq_step` is the
    /// host's flag: non-zero picks spectrum A, zero spectrum B. Fields of `out` that the
    /// original leaves alone are left alone. Returns the HRESULT.
    pub fn get_timed_level(&mut self, variable_freq_step: bool, clock: Option<Clock>, out: &mut RawLevels) -> i32 {
        match clock.map(|c| c.state) {
            None | Some(0) => out.state = 0,
            Some(s @ (1 | 2)) => out.state = s,
            Some(_) => {} // other values leave the state as it was
        }
        out.time_stamp = 0;
        let Some(clock) = clock else { return 0 };
        if out.state == 0 {
            return 0;
        }
        let t = clock.time + self.latency;
        while let Some(head) = self.queue.front() {
            if t <= head.time || self.queue.len() == 1 {
                let spectrum = if variable_freq_step { &head.spectrum_a } else { &head.spectrum_b };
                let c1 = if self.channels < 2 { 0 } else { 1 };
                out.frequency[0] = spectrum[0];
                out.frequency[1] = spectrum[c1];
                out.waveform[0] = head.waveform[0];
                out.waveform[1] = head.waveform[c1];
                out.time_stamp = head.time;
                return 0;
            }
            self.queue.pop_front();
        }
        E_POINTER
    }

    /// What the visualization host's render tick (0x4b72492d) passes to the effect:
    /// `GetTimedLevel`, or silence (zero spectra, 0x80 waveforms, stopped, time 0)
    /// when that fails or reports state 0.
    pub fn host_levels(&mut self, variable_freq_step: bool, clock: Option<Clock>) -> TimedLevel {
        let mut raw = RawLevels { frequency: [[0; BINS]; 2], waveform: [[0; BINS]; 2], state: 0, time_stamp: 0 };
        let hr = self.get_timed_level(variable_freq_step, clock, &mut raw);
        let state = match raw.state {
            1 => PlayState::Paused,
            2 => PlayState::Playing,
            _ => PlayState::Stopped,
        };
        if hr < 0 || state == PlayState::Stopped {
            return TimedLevel {
                frequency: [[0; BINS]; 2],
                waveform: [[0x80; BINS]; 2],
                state: PlayState::Stopped,
                time_stamp: 0,
            };
        }
        TimedLevel { frequency: raw.frequency, waveform: raw.waveform, state, time_stamp: raw.time_stamp }
    }

    /// 0x4b722984.
    fn analyse(&mut self, pcm: &[u8], frame: &mut Frame, emit: &mut impl FnMut(&Frame)) {
        let block = self.block_align();
        let rate = self.rate as i64;
        let hop = self.rate as usize / 30;
        let end = pcm.len();
        // The time of the window's first sample.
        self.time += (self.count as i64 * -10_000_000) / rate;
        let mut start = 0usize;
        let mut p = 0usize;
        if self.pending > 0 {
            p = self.pending * block;
            self.time += self.pending as i64 * 10_000_000 / rate;
            self.pending = 0;
        }
        if !self.fill(pcm, p) {
            return;
        }
        loop {
            self.count = 0;
            frame.time = self.time;
            for ch in 0..self.channels {
                self.spectrum(ch, frame);
                frame.waveform[ch].copy_from_slice(&self.wave[ch][..BINS]);
            }
            emit(frame);
            start += block * hop;
            self.time += hop as i64 * 10_000_000 / rate;
            if end < start {
                self.pending = WINDOW - hop;
                return;
            }
            if hop < WINDOW {
                for ch in 0..self.channels {
                    self.window[ch].copy_within(hop.., 0);
                    self.wave[ch].copy_within(hop.., 0);
                }
                self.count += WINDOW - hop;
            }
            if !self.fill(pcm, start) {
                return;
            }
        }
    }

    /// 0x4b72286b: de-interleave from `pcm[p..]` until the windows are full.
    fn fill(&mut self, pcm: &[u8], mut p: usize) -> bool {
        if self.count >= WINDOW {
            return true;
        }
        let b = self.bytes;
        while p < pcm.len() {
            for ch in 0..self.channels {
                let v: i32 = match b {
                    1 => (pcm[p] as i32 - 0x80) * 0x100,
                    _ => i16::from_le_bytes([pcm[p + b - 2], pcm[p + b - 1]]) as i32,
                };
                self.window[ch][self.count] = v as f32;
                let top = pcm[p + b - 1];
                self.wave[ch][self.count] = if b > 1 { top.wrapping_sub(0x80) } else { top };
                p += b;
            }
            self.count += 1;
            if self.count >= WINDOW {
                return true;
            }
        }
        false
    }

    /// 0x4b72212c: one channel's spectra.
    fn spectrum(&mut self, ch: usize, frame: &mut Frame) {
        let buf = &mut self.buf;
        self.fft.forward_windowed(&mut self.window[ch], buf);

        // Power of bins 1..1023, in place. (re² + im²) · 2⁻²² in a register, stored.
        for k in 1..BINS {
            let re = buf[k] as f64;
            let im = buf[WINDOW - k] as f64;
            buf[k] = ((re * re + im * im) * (1.0 / 4194304.0)) as f32;
        }

        // The first bin at or above 20 Hz.
        let step = self.rate as f32 as f64 * (1.0 / 2048.0); // stored as a float: exact
        let skip = skip_bins(self.rate);

        // Spectrum B: bins skip+1.., at the audio's own spacing.
        let b = &mut frame.spectrum_b[ch];
        b.fill(0);
        let nb = (0x3ff - skip as i32).max(0) as usize;
        for (i, out) in b.iter_mut().enumerate().take(nb) {
            *out = self.db.convert(buf[skip + 1 + i]);
        }

        // Spectrum A: resampled to 44.1 kHz bin spacing.
        let d = 21.533203125f64 - step;
        if d < -0.0010000000474974513 || d > 0.0010000000474974513 {
            self.resample(skip);
        } else if skip > 0 && skip <= 0x400 {
            buf.copy_within(skip..BINS, 0);
            buf[BINS - skip..BINS].fill(0.0);
        }
        let buf = &self.buf;
        for (out, &v) in frame.spectrum_a[ch].iter_mut().zip(&buf[..BINS]) {
            *out = self.db.convert(if v <= 0.0 { 1.0 } else { v });
        }
    }

    /// 0x4b721560: average the power bins into 21.533203125 Hz wide bins.
    // `!(need > 0.0)` is the original's test: a NaN ends the loop too.
    #[allow(clippy::neg_cmp_op_on_partial_ord)]
    fn resample(&mut self, mut idx: usize) {
        let step = self.rate as f32 as f64 * (1.0 / 2048.0);
        let ratio = (21.533203125f64 / step) as f32;
        let out = &mut self.resampled;
        out.fill(0.0);
        let buf = &self.buf;
        let mut rem = 1.0f32; // stored between outputs
        for o in out.iter_mut() {
            if idx >= 0x400 {
                break;
            }
            let mut acc = 0.0f64;
            let mut need = ratio as f64;
            if need > 0.0 {
                let mut r = rem as f64;
                loop {
                    let cand = if need <= r { need } else { r };
                    let take = if cand > 1.0 { 1.0 } else { cand };
                    // No bounds check here: this can read past bin 1023 into the raw FFT.
                    acc += take * buf[idx] as f64;
                    need -= take;
                    r -= take;
                    if r <= 0.0 {
                        idx += 1;
                        r = 1.0;
                    }
                    if !(need > 0.0) {
                        break;
                    }
                }
                rem = r as f32;
            }
            *o = acc as f32;
        }
        self.buf[..BINS].copy_from_slice(&self.resampled);
    }
}

/// The 20 Hz cut: the original's loop, unrolled by three. Returns the index of the
/// first bin used by spectrum A (B starts one higher).
fn skip_bins(rate: u32) -> usize {
    let s = rate as f32 as f64 * (1.0 / 2048.0);
    let mut f = 0.0f64;
    let mut n = 1usize;
    loop {
        if f >= 20.0 {
            return n;
        }
        f += s;
        if f >= 20.0 {
            return n + 1;
        }
        f += s;
        if f >= 20.0 {
            return n + 2;
        }
        f += s;
        n += 3;
        if n >= 0x400 {
            return n;
        }
    }
}

/// The fast log: `mant[(bits >> 12) & 0x7ff] + expo[(bits >> 23) & 0xff]` on a
/// float's bit pattern, clamped to a byte. 255/80 units per dB of power.
pub(crate) struct DbTables {
    mant: [i32; 2048],
    expo: [i32; 256],
}

impl DbTables {
    pub(crate) fn new() -> Self {
        // The tables in wmp.dll (0x4b9aee18, 0x4b9b0e18) are exactly these, rounded
        // as C's (int)(v + 0.5). No entry is within 0.0003 of a rounding boundary,
        // so libm differences can't change them.
        const UNITS_PER_DB: f64 = 255.0 / 80.0;
        let mut mant = [0; 2048];
        for (i, m) in mant.iter_mut().enumerate() {
            *m = (UNITS_PER_DB * 10.0 * (1.0 + i as f64 / 2048.0).log10() + 0.5) as i32;
        }
        let mut expo = [0; 256];
        let per_octave = UNITS_PER_DB * 10.0 * 2f64.log10();
        for (e, x) in expo.iter_mut().enumerate() {
            *x = (per_octave * (e as f64 - 127.0) + 0.5) as i32;
        }
        DbTables { mant, expo }
    }

    #[inline]
    pub(crate) fn convert(&self, v: f32) -> u8 {
        let bits = v.to_bits();
        let x = self.mant[(bits >> 12 & 0x7ff) as usize] + self.expo[(bits >> 23 & 0xff) as usize];
        x.clamp(0, 255) as u8
    }
}

/// The DMO's FFT object (+0x64): a Blackman-Harris window and a real-valued
/// split-radix FFT (Sorensen et al. 1987), float data, x87 arithmetic.
struct Fft {
    n: usize,
    log2n: u32,
    /// `sin(π·k/n)` for k in 0..2n.
    sin: Vec<f32>,
    window: Vec<f32>,
}

impl Fft {
    /// 0x4b6410ad.
    fn new(n: usize) -> Self {
        let mut sin = vec![0.0f32; 2 * n];
        for k in 1..n / 2 {
            let v = fsin((core::f64::consts::PI / n as f64) * k as f64).to_f32();
            sin[k] = v;
            sin[n - k] = v;
            sin[n + k] = -v;
            sin[2 * n - k] = -v;
        }
        sin[n / 2] = 1.0;
        sin[3 * n / 2] = -1.0;

        let step = core::f64::consts::TAU / (n - 1) as f64;
        let window = (0..n)
            .map(|i| {
                let x = i as f64 * step;
                let c2 = fcos(x + x).fmul(0.14128);
                let t = 0.35875 - fcos(x).fmul(0.48829);
                let c3 = fcos(x * 3.0).fmul(0.01168);
                ((t + c2) - c3) as f32
            })
            .collect();
        Fft { n, log2n: n.trailing_zeros(), sin, window }
    }

    /// 0x4b722791 with windowing: `input *= window` in place, then the FFT into `out`
    /// (halfcomplex: `re[k] = out[k]`, `im[k] = out[n - k]`).
    fn forward_windowed(&self, input: &mut [f32], out: &mut [f32]) {
        for (x, w) in input.iter_mut().zip(&self.window) {
            *x *= *w;
        }
        self.forward(input, out);
    }

    /// 0x4b721c7e.
    fn forward(&self, input: &[f32], x: &mut [f32]) {
        let n = self.n;
        // Bit-reversed copy.
        let mut j = 0usize;
        for i in 0..n - 1 {
            if i < j {
                x[j] = input[i];
                x[i] = input[j];
            } else if i == j {
                x[i] = input[i];
            }
            let mut k = n / 2;
            while k <= j {
                j -= k;
                k /= 2;
            }
            j += k;
        }
        x[n - 1] = input[n - 1];

        // Length-2 butterflies.
        let (mut is, mut id) = (0usize, 4usize);
        while is < n - 1 {
            let mut i0 = is;
            while i0 < n {
                let a = x[i0] as f64;
                let b = x[i0 + 1] as f64;
                x[i0] = (a + b) as f32;
                x[i0 + 1] = (a - b) as f32;
                i0 += id;
            }
            is = 2 * id - 2;
            id *= 4;
        }

        // L-shaped butterflies.
        const C: f64 = 0.70710677f32 as f64;
        let mut stride = n; // sine table step, halved per stage
        let mut n2 = 4usize;
        for _ in 1..self.log2n {
            stride /= 2;
            let n4 = n2 / 4;
            let n8 = n2 / 8;
            let (mut is, mut id) = (0usize, 2 * n2);
            while is < n {
                let mut i = is;
                while i < n {
                    let (i1, i3, i4) = (i, i + 2 * n4, i + 3 * n4);
                    let t1 = x[i4] as f64 + x[i3] as f64;
                    x[i4] = (x[i4] as f64 - x[i3] as f64) as f32;
                    x[i3] = (x[i1] as f64 - t1) as f32;
                    x[i1] = (t1 + x[i1] as f64) as f32;
                    if n4 > 1 {
                        let (j1, j2, j3, j4) = (i1 + n8, i + n4 + n8, i3 + n8, i4 + n8);
                        let a = (x[j4] as f64 + x[j3] as f64) * C;
                        let b = (x[j3] as f64 - x[j4] as f64) * C;
                        let x2 = x[j2] as f64;
                        x[j4] = (x2 - a) as f32;
                        x[j3] = (-x2 - a) as f32;
                        x[j2] = (x[j1] as f64 - b) as f32;
                        x[j1] = (b + x[j1] as f64) as f32;
                    }
                    i += id;
                }
                is = 2 * id - n2;
                id *= 4;
            }

            for jj in 1..n8 {
                let k1 = jj * stride;
                let k3 = 3 * k1;
                let cc1 = self.sin[k1 + n / 2] as f64;
                let ss1 = self.sin[k1] as f64;
                let cc3 = self.sin[k3 + n / 2] as f64;
                let ss3 = self.sin[k3] as f64;
                let (mut is, mut id) = (0usize, 2 * n2);
                while is < n {
                    let mut i = is;
                    while i < n {
                        let i1 = i + jj;
                        let i2 = i + n4 - jj;
                        let i3 = i + n4 + jj;
                        let i4 = i + 2 * n4 - jj;
                        let i5 = i + 2 * n4 + jj;
                        let i6 = i + 3 * n4 - jj;
                        let i7 = i + 3 * n4 + jj;
                        let i8 = i + 4 * n4 - jj;
                        let (x5, x6, x7, x8) = (x[i5] as f64, x[i6] as f64, x[i7] as f64, x[i8] as f64);
                        let t6 = ss1 * x6 + cc1 * x5;
                        let t8 = cc1 * x6 - ss1 * x5;
                        let t3 = cc3 * x7 + ss3 * x8;
                        let t10 = (cc3 * x8 - ss3 * x7) as f32 as f64;
                        let t7 = (t3 + t6) as f32 as f64;
                        let t9 = (t10 + t8) as f32 as f64;
                        let t6b = (t6 - t3) as f32 as f64;
                        let t8b = t8 - t10;
                        let x4 = x[i4] as f64;
                        x[i5] = (t9 - x4) as f32;
                        x[i8] = (t9 + x4) as f32;
                        let x3 = x[i3] as f64;
                        x[i6] = (-x3 - t6b) as f32;
                        x[i7] = (x3 - t6b) as f32;
                        let x1 = x[i1] as f64;
                        x[i4] = (x1 - t7) as f32;
                        x[i1] = (t7 + x1) as f32;
                        let x2 = x[i2] as f64;
                        x[i2] = (x2 - t8b) as f32;
                        x[i3] = (t8b + x2) as f32;
                        i += id;
                    }
                    is = 2 * id - n2;
                    id *= 4;
                }
            }
            n2 *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_tables_match_known_entries() {
        let t = DbTables::new();
        // Transitions of the mantissa table and samples of the exponent table, read from wmp.dll.
        for (i, v) in [(75, 0), (76, 1), (235, 2), (1000, 6), (1228, 7), (2020, 10), (2047, 10)] {
            assert_eq!(t.mant[i], v, "mant[{i}]");
        }
        for (e, v) in [(0, -1218), (120, -66), (126, -9), (127, 0), (128, 10), (134, 67), (255, 1228)] {
            assert_eq!(t.expo[e], v, "expo[{e}]");
        }
    }

    #[test]
    fn fft_matches_a_plain_dft() {
        let fft = Fft::new(WINDOW);
        let input: Vec<f32> = (0..WINDOW).map(|i| ((i * 7919) % 2000) as f32 - 1000.0).collect();
        let mut out = vec![0.0; WINDOW];
        fft.forward(&input, &mut out);
        for k in [0usize, 1, 5, 100, 511, 1023, 1024] {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (i, &v) in input.iter().enumerate() {
                let a = -core::f64::consts::TAU * (i * k) as f64 / WINDOW as f64;
                re += v as f64 * a.cos();
                im += v as f64 * a.sin();
            }
            let got_im = if k == 0 || k == WINDOW / 2 { 0.0 } else { out[WINDOW - k] as f64 };
            let scale = 1e-4 * (re.abs() + im.abs() + 1e4);
            assert!((out[k] as f64 - re).abs() < scale, "re[{k}] {} vs {re}", out[k]);
            assert!((got_im.abs() - im.abs()).abs() < scale, "im[{k}] {got_im} vs {im}");
        }
    }

    #[test]
    fn skips_bins_below_20_hz() {
        assert_eq!(skip_bins(44100), 2);
        assert_eq!(skip_bins(48000), 2);
        assert_eq!(skip_bins(8000), 7);
    }
}
