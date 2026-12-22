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

/// Samples not yet taken by the render loop: interleaved, one or two channels.
struct Queue {
    data: Vec<f32>,
    /// Total sample frames received, to tell whether audio is flowing.
    frames: u64,
}

/// The rate WMP's analysis usually saw: most music is 44.1 kHz, and the DMO sat
/// before the mixer. The sound server resamples if the device runs at another rate.
const PREFERRED_RATE: u32 = 44_100;

pub struct Capture {
    _stream: Stream,
    ring: Arc<Mutex<Queue>>,
    error: Arc<Mutex<Option<String>>>,
    pub description: String,
    pub sample_rate: u32,
    /// 1 or 2: a mono device stays mono, as a mono file did in WMP; more channels
    /// are cut to the first two.
    pub channels: u16,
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
        let ring = Arc::new(Mutex::new(Queue { data: Vec::new(), frames: 0 }));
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
        // Ask for 44.1 kHz and ~10 ms buffers, so frames arrive steadily (servers
        // otherwise deliver large chunks, e.g. PulseAudio's default record fragment);
        // fall back to the device's own rate, then to its default buffers.
        let (default_rate, default_buffer) = (config.sample_rate, config.buffer_size);
        let mut attempts = Vec::new();
        for rate in [PREFERRED_RATE, default_rate] {
            attempts.push((rate, cpal::BufferSize::Fixed((rate / 100).max(64))));
        }
        attempts.push((default_rate, default_buffer));
        let mut stream = None;
        let mut last_error = None;
        for (rate, buffer) in attempts {
            config.sample_rate = rate;
            config.buffer_size = buffer;
            match open(&config) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(e) => last_error = Some(e),
            }
        }
        let stream = stream.ok_or_else(|| format!("{description}: {}", last_error.unwrap()))?;
        stream.play().map_err(|e| format!("{description}: {e}"))?;
        let channels = config.channels.min(2);
        Ok(Self { _stream: stream, ring, error, description, sample_rate: config.sample_rate, channels })
    }

    /// Moves the samples received since the last call into `out` (interleaved,
    /// [`channels`](Self::channels) per frame). Returns the number of sample
    /// frames received so far.
    pub fn take(&self, out: &mut Vec<f32>) -> u64 {
        let mut q = self.ring.lock().unwrap();
        out.clear();
        std::mem::swap(out, &mut q.data);
        q.frames
    }

    /// The last stream error, if any.
    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap().clone()
    }
}

fn build<T>(
    device: &Device,
    config: &StreamConfig,
    ring: &Arc<Mutex<Queue>>,
    error: &Arc<Mutex<Option<String>>>,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let keep = channels.min(2);
    // Two seconds at most, should the render loop stall.
    let cap = 2 * config.sample_rate as usize * keep;
    let ring = ring.clone();
    let error = error.clone();
    device.build_input_stream::<T, _, _>(
        *config,
        move |data, _| {
            let mut q = ring.lock().unwrap();
            for frame in data.chunks_exact(channels) {
                q.data.extend(frame[..keep].iter().map(|s| s.to_sample::<f32>()));
                q.frames += 1;
            }
            if q.data.len() > cap {
                let excess = q.data.len() - cap;
                q.data.drain(..excess);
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
