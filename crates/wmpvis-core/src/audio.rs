//! The audio data WMP hands to visualizations every frame (`TimedLevel` in `effects.h`).

pub const SA_BUFFER_SIZE: usize = 1024;

/// `PlayerState` in `effects.h`. Visualizations only render while `Playing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum PlayState {
    #[default]
    Stopped = 0,
    Paused = 1,
    Playing = 2,
}

/// One frame of audio data, laid out like the original struct.
#[derive(Clone, Debug)]
pub struct TimedLevel {
    /// Spectrum per channel: 1024 linear bins, 0..=255.
    pub frequency: [[u8; SA_BUFFER_SIZE]; 2],
    /// Waveform per channel: 1024 samples, unsigned, 128 is silence.
    pub waveform: [[u8; SA_BUFFER_SIZE]; 2],
    pub state: PlayState,
    /// Presentation time in 100 ns units. Alchemy never reads it.
    pub time_stamp: i64,
}

impl Default for TimedLevel {
    fn default() -> Self {
        Self {
            frequency: [[0; SA_BUFFER_SIZE]; 2],
            waveform: [[128; SA_BUFFER_SIZE]; 2],
            state: PlayState::Playing,
            time_stamp: 0,
        }
    }
}

impl TimedLevel {
    /// Size of one record in the harness's `levels.raw`.
    pub const RAW_LEN: usize = 4 * SA_BUFFER_SIZE;

    /// Parses one `levels.raw` record (`frequency[2][1024]` then `waveform[2][1024]`).
    pub fn from_raw(raw: &[u8], state: PlayState, time_stamp: i64) -> Self {
        assert_eq!(raw.len(), Self::RAW_LEN);
        let mut t = Self { state, time_stamp, ..Self::default() };
        let (f, w) = raw.split_at(2 * SA_BUFFER_SIZE);
        for ch in 0..2 {
            let r = ch * SA_BUFFER_SIZE..(ch + 1) * SA_BUFFER_SIZE;
            t.frequency[ch].copy_from_slice(&f[r.clone()]);
            t.waveform[ch].copy_from_slice(&w[r]);
        }
        t
    }

    /// Inverse of [`from_raw`](Self::from_raw).
    pub fn to_raw(&self, out: &mut [u8]) {
        assert_eq!(out.len(), Self::RAW_LEN);
        for ch in 0..2 {
            out[ch * SA_BUFFER_SIZE..][..SA_BUFFER_SIZE].copy_from_slice(&self.frequency[ch]);
            out[(2 + ch) * SA_BUFFER_SIZE..][..SA_BUFFER_SIZE].copy_from_slice(&self.waveform[ch]);
        }
    }
}
