//! Audio capture through cpal into a ring buffer that the render loop reads.
//!
//! Everything here is platform independent except [`loopback_device`], which
//! picks the device that carries "what is playing":
//! - Linux: the default sink's monitor source on PulseAudio (or pipewire-pulse);
//! - Windows (WASAPI) and macOS 14.6+ (CoreAudio): the default output device
//!   itself, since cpal records in loopback mode when an input stream is
//!   opened on an output device.

use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, Host, SampleFormat, SizedSample, Stream, StreamConfig};
use wmpvis_core::analysis::FFT_SIZE;

/// Where to capture from.
#[derive(Clone, Debug)]
pub enum Source {
    /// What the system is playing.
    Playback,
    /// The default input device (microphone).
    DefaultInput,
    /// The first input device whose name or id contains this text.
    Named(String),
}

/// The latest samples of up to two channels.
struct Ring {
    data: [Vec<f32>; 2],
    pos: usize,
    /// Total frames received, to tell whether audio is flowing.
    frames: u64,
}

const RING_LEN: usize = 4 * FFT_SIZE;

impl Ring {
    fn push(&mut self, left: f32, right: f32) {
        self.data[0][self.pos] = left;
        self.data[1][self.pos] = right;
        self.pos = (self.pos + 1) % RING_LEN;
        self.frames += 1;
    }
}

pub struct Capture {
    _stream: Stream,
    ring: Arc<Mutex<Ring>>,
    error: Arc<Mutex<Option<String>>>,
    pub description: String,
    pub sample_rate: u32,
}

impl Capture {
    pub fn open(source: &Source) -> Result<Self, String> {
        let host = host();
        let device = match source {
            Source::Playback => loopback_device(&host)?,
            Source::DefaultInput => host.default_input_device().ok_or("no default input device")?,
            Source::Named(text) => find_input(&host, text)?,
        };
        let description = device_label(&device);
        let supported = if device.supports_input() {
            device.default_input_config()
        } else {
            // Loopback on an output device (WASAPI, CoreAudio).
            device.default_output_config()
        }
        .map_err(|e| format!("{description}: {e}"))?;
        let mut config: StreamConfig = supported.config();
        let ring = Arc::new(Mutex::new(Ring { data: [vec![0.0; RING_LEN], vec![0.0; RING_LEN]], pos: 0, frames: 0 }));
        let error = Arc::new(Mutex::new(None));
        let open = |config: &StreamConfig| match supported.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, config, &ring, &error),
            SampleFormat::I16 => build::<i16>(&device, config, &ring, &error),
            SampleFormat::U16 => build::<u16>(&device, config, &ring, &error),
            SampleFormat::I32 => build::<i32>(&device, config, &ring, &error),
            SampleFormat::U8 => build::<u8>(&device, config, &ring, &error),
            SampleFormat::F64 => build::<f64>(&device, config, &ring, &error),
            f => Err(cpal::Error::with_message(cpal::ErrorKind::UnsupportedConfig, format!("sample format {f}"))),
        };
        // Ask for ~10 ms buffers so the analysis window slides smoothly from
        // frame to frame (servers otherwise deliver large chunks, e.g. PulseAudio's
        // default record fragment); fall back to the device's default.
        let default_buffer = config.buffer_size;
        config.buffer_size = cpal::BufferSize::Fixed((config.sample_rate / 100).max(64));
        let stream = match open(&config) {
            Ok(s) => s,
            Err(_) => {
                config.buffer_size = default_buffer;
                open(&config).map_err(|e| format!("{description}: {e}"))?
            }
        };
        stream.play().map_err(|e| format!("{description}: {e}"))?;
        Ok(Self { _stream: stream, ring, error, description, sample_rate: config.sample_rate })
    }

    /// Copies the latest [`FFT_SIZE`] frames of each channel, oldest first.
    /// Returns the number of frames received so far.
    pub fn latest(&self, out: &mut [Vec<f32>; 2]) -> u64 {
        let ring = self.ring.lock().unwrap();
        for (ch, o) in out.iter_mut().enumerate() {
            o.resize(FFT_SIZE, 0.0);
            let start = (ring.pos + RING_LEN - FFT_SIZE) % RING_LEN;
            let (a, b) = ring.data[ch].split_at(start);
            let first = b.len().min(FFT_SIZE);
            o[..first].copy_from_slice(&b[..first]);
            o[first..].copy_from_slice(&a[..FFT_SIZE - first]);
        }
        ring.frames
    }

    /// The last stream error, if any.
    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap().clone()
    }
}

fn build<T>(
    device: &Device,
    config: &StreamConfig,
    ring: &Arc<Mutex<Ring>>,
    error: &Arc<Mutex<Option<String>>>,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let ring = ring.clone();
    let error = error.clone();
    device.build_input_stream::<T, _, _>(
        *config,
        move |data, _| {
            let mut ring = ring.lock().unwrap();
            for frame in data.chunks_exact(channels) {
                let left = frame[0].to_sample::<f32>();
                let right = if channels > 1 { frame[1].to_sample::<f32>() } else { left };
                ring.push(left, right);
            }
        },
        move |e| *error.lock().unwrap() = Some(e.to_string()),
        None,
    )
}

fn host() -> Host {
    #[cfg(target_os = "linux")]
    if let Ok(h) = cpal::host_from_id(cpal::HostId::PulseAudio) {
        return h;
    }
    cpal::default_host()
}

fn device_label(device: &Device) -> String {
    device.description().map(|d| d.name().to_owned()).unwrap_or_else(|_| "unknown device".into())
}

fn device_id(device: &Device) -> String {
    device.id().map(|i| i.id().to_owned()).unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn loopback_device(host: &Host) -> Result<Device, String> {
    if host.id() != cpal::HostId::PulseAudio {
        return Err("capturing playback needs a PulseAudio server (or PipeWire's pipewire-pulse)".into());
    }
    let sink = host.default_output_device().ok_or("no default output device")?;
    let monitor = format!("{}.monitor", device_id(&sink));
    host.input_devices()
        .map_err(|e| e.to_string())?
        .find(|d| device_id(d) == monitor)
        .ok_or_else(|| format!("the default sink has no monitor source ({monitor})"))
}

#[cfg(not(target_os = "linux"))]
fn loopback_device(host: &Host) -> Result<Device, String> {
    host.default_output_device().ok_or_else(|| "no default output device".into())
}

fn find_input(host: &Host, text: &str) -> Result<Device, String> {
    let text = text.to_lowercase();
    host.input_devices()
        .map_err(|e| e.to_string())?
        .find(|d| device_label(d).to_lowercase().contains(&text) || device_id(d).to_lowercase().contains(&text))
        .ok_or_else(|| format!("no input device matches {text:?} (see --list-devices)"))
}

/// Prints the input devices, for `--list-devices`.
pub fn list_devices() -> Result<(), String> {
    let host = host();
    println!("host: {}", host.id());
    for d in host.input_devices().map_err(|e| e.to_string())? {
        println!("  {}  ({})", device_label(&d), device_id(&d));
    }
    Ok(())
}
