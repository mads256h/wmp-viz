//! Compares wmp.dll's audio analysis with the port (`wmpvis_core::sa`).
//!
//! ```text
//! sadiff gen SIGNAL OUT.pcm [--rate 44100] [--channels 2] [--bits 16] [--seconds 10] [--seed 1]
//! sadiff gen-events CAPTURE_DIR [--rate 44100] [--channels 2] [--bits 16] [--chunk BYTES[,..]] [--seconds 10] [--seed 1]
//! sadiff CAPTURE_DIR [--quiet]
//! ```
//! `gen-events` writes CAPTURE_DIR/events.txt, a playback script (buffers, clock readings,
//! pauses, seeks, latency changes, `GetTimedLevel` calls) for `run_sa.sh` to play against
//! the DLL; the comparison then also replays it through the port and compares every
//! `GetTimedLevel` result (`gtl.raw`).
//! `gen` writes deterministic test PCM. SIGNAL is one of: noise, sweep, tones, music,
//! clip, silence, impulses, quiet, mix (all of them in turn).
//!
//! A capture is made by `harness/run_sa.sh`: `meta.txt`, `input.pcm` and the DMO's
//! frames in `sa.raw`. The port replays `input.pcm` in the same buffers and every
//! frame (timestamp, both spectra, waveform) must match byte for byte.

#![allow(clippy::needless_range_loop)] // channel loops index several parallel arrays

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use wmpvis_core::sa::{BINS, Clock, Frame, RawLevels, SpectrumAnalyzer};

const RECORD: usize = 8 + 6 * BINS;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("gen") => generate(&args[1..]),
        Some("gen-events") => generate_events(&args[1..]),
        Some(dir) if !dir.starts_with('-') => compare(Path::new(dir), args.iter().any(|a| a == "--quiet")),
        _ => Err("usage: sadiff gen SIGNAL OUT.pcm [options] | sadiff CAPTURE_DIR [--quiet]".into()),
    };
    match r {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("sadiff: {e}");
            ExitCode::from(2)
        }
    }
}

fn compare(dir: &Path, quiet: bool) -> Result<bool, String> {
    let meta = fs::read_to_string(dir.join("meta.txt")).map_err(|e| format!("meta.txt: {e}"))?;
    let meta: HashMap<&str, &str> = meta.lines().filter_map(|l| l.split_once('=')).collect();
    let get = |k: &str| -> Result<u64, String> {
        meta.get(k).ok_or(format!("meta.txt lacks {k}"))?.trim().parse().map_err(|e| format!("{k}: {e}"))
    };
    let (rate, channels, bits) = (get("rate")? as u32, get("channels")? as u16, get("bits")? as u16);
    let chunks: Vec<usize> = meta
        .get("chunk")
        .ok_or("meta.txt lacks chunk")?
        .split(',')
        .map(|c| c.trim().parse().map_err(|e| format!("chunk: {e}")))
        .collect::<Result<_, String>>()?;
    if get("record")? as usize != RECORD {
        return Err("record size mismatch".into());
    }
    let pcm = fs::read(dir.join("input.pcm")).map_err(|e| format!("input.pcm: {e}"))?;
    let reference = fs::read(dir.join("sa.raw")).map_err(|e| format!("sa.raw: {e}"))?;
    let mut sa = SpectrumAnalyzer::new(rate, channels, bits).map_err(|e| format!("format: {e:?}"))?;
    let align = sa.block_align();
    let len = pcm.len() - pcm.len() % align;

    let mut ours: Vec<u8> = Vec::with_capacity(reference.len());
    let mut pos = 0;
    for &chunk in chunks.iter().cycle() {
        if pos >= len {
            break;
        }
        let n = chunk.min(len - pos);
        let t = (pos / align) as i64 * 10_000_000 / rate as i64;
        sa.process(&pcm[pos..pos + n], t, |f| ours.extend_from_slice(&record(f, channels)));
        pos += n;
    }

    let events_ok = if dir.join("events.txt").exists() {
        compare_events(dir, &pcm[..len], rate, channels, bits, &chunks, quiet)?
    } else {
        true
    };
    if dir.join("events.txt").exists() {
        return Ok(events_ok);
    }

    let (nr, no) = (reference.len() / RECORD, ours.len() / RECORD);
    let mut bad = 0usize;
    let mut first = None;
    for i in 0..nr.min(no) {
        let (a, b) = (&reference[i * RECORD..][..RECORD], &ours[i * RECORD..][..RECORD]);
        if a != b {
            bad += 1;
            first.get_or_insert(i);
        }
    }
    if let Some(i) = first {
        let (a, b) = (&reference[i * RECORD..][..RECORD], &ours[i * RECORD..][..RECORD]);
        describe(i, a, b);
    }
    let ok = bad == 0 && nr == no;
    if !quiet || !ok {
        println!(
            "{}: {} frames (port {}), {} differ{}",
            dir.display(),
            nr,
            no,
            bad,
            if ok { ", identical" } else { "" }
        );
    }
    Ok(ok)
}

const GTL_RECORD: usize = 16 + 4 * BINS;

fn compare_events(
    dir: &Path,
    pcm: &[u8],
    rate: u32,
    channels: u16,
    bits: u16,
    chunks: &[usize],
    quiet: bool,
) -> Result<bool, String> {
    let script = fs::read_to_string(dir.join("events.txt")).map_err(|e| format!("events.txt: {e}"))?;
    let reference = fs::read(dir.join("gtl.raw")).map_err(|e| format!("gtl.raw: {e}"))?;
    let mut sa = SpectrumAnalyzer::new(rate, channels, bits).map_err(|e| format!("format: {e:?}"))?;
    let align = sa.block_align();
    let mut clock: Option<Clock> = None;
    let (mut pos, mut ci) = (0usize, 0usize);
    let mut ours = Vec::with_capacity(reference.len());
    for line in script.lines() {
        let mut f = line.split_whitespace();
        let op = f.next().unwrap_or("");
        let a1: i64 = f.next().map_or(Ok(0), str::parse).map_err(|e| format!("{line}: {e}"))?;
        let a2: i64 = f.next().map_or(Ok(0), str::parse).map_err(|e| format!("{line}: {e}"))?;
        match op {
            "C" => clock = Some(Clock { time: a1, state: a2 as i32 }),
            "N" => clock = None,
            "L" => {
                sa.set_latency_ms(a1 as i32);
            }
            "G" => {
                let mut out = RawLevels {
                    frequency: [[0xcd; BINS]; 2],
                    waveform: [[0xcd; BINS]; 2],
                    state: 0xcdcdcdcdu32 as i32,
                    time_stamp: 0xcdcdcdcdcdcdcdcdu64 as i64,
                };
                let hr = sa.get_timed_level(a1 != 0, clock, &mut out);
                ours.extend_from_slice(&hr.to_le_bytes());
                ours.extend_from_slice(&out.state.to_le_bytes());
                ours.extend_from_slice(&out.time_stamp.to_le_bytes());
                for block in [&out.frequency, &out.waveform] {
                    for ch in block {
                        ours.extend_from_slice(ch);
                    }
                }
            }
            "P" if pos < pcm.len() => {
                let n = chunks[ci % chunks.len()].min(pcm.len() - pos);
                ci += 1;
                let t = (pos / align) as i64 * 10_000_000 / rate as i64;
                sa.push(&pcm[pos..pos + n], t, clock.map(|c| c.time));
                pos += n;
            }
            _ => {}
        }
    }
    let (nr, no) = (reference.len() / GTL_RECORD, ours.len() / GTL_RECORD);
    let mut bad = 0;
    for i in 0..nr.min(no) {
        let (a, b) = (&reference[i * GTL_RECORD..][..GTL_RECORD], &ours[i * GTL_RECORD..][..GTL_RECORD]);
        if a != b {
            if bad == 0 {
                let hdr = |r: &[u8]| {
                    (
                        i32::from_le_bytes(r[0..4].try_into().unwrap()),
                        i32::from_le_bytes(r[4..8].try_into().unwrap()),
                        i64::from_le_bytes(r[8..16].try_into().unwrap()),
                    )
                };
                let diffs = (16..GTL_RECORD).filter(|&k| a[k] != b[k]).count();
                println!("get {i}: (hr, state, time) {:?} vs port {:?}; {diffs} level bytes differ", hdr(a), hdr(b));
            }
            bad += 1;
        }
    }
    let ok = bad == 0 && nr == no;
    if !quiet || !ok {
        println!(
            "{}: {} GetTimedLevel calls (port {}), {} differ{}",
            dir.display(),
            nr,
            no,
            bad,
            if ok { ", identical" } else { "" }
        );
    }
    Ok(ok)
}

/// A playback script: buffers are processed ahead of the clock, renders come at about
/// 30 fps with jitter, and the run passes through pauses, stops, seeks (the clock jumps
/// back), latency changes and stretches without a clock.
fn generate_events(args: &[String]) -> Result<bool, String> {
    let (mut rate, mut channels, mut bits, mut seconds, mut seed) = (44100u64, 2u64, 16u64, 10.0f64, 1u32);
    let mut chunks: Vec<u64> = Vec::new();
    let mut pos = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut v = || it.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--rate" => rate = v()?.parse().map_err(|e| format!("--rate: {e}"))?,
            "--channels" => channels = v()?.parse().map_err(|e| format!("--channels: {e}"))?,
            "--bits" => bits = v()?.parse().map_err(|e| format!("--bits: {e}"))?,
            "--seconds" => seconds = v()?.parse().map_err(|e| format!("--seconds: {e}"))?,
            "--seed" => seed = v()?.parse().map_err(|e| format!("--seed: {e}"))?,
            "--chunk" => {
                chunks =
                    v()?.split(',').map(|c| c.parse().map_err(|e| format!("--chunk: {e}"))).collect::<Result<_, _>>()?
            }
            _ => pos.push(a.clone()),
        }
    }
    let [dir] = &pos[..] else { return Err("gen-events needs CAPTURE_DIR".into()) };
    let align = channels * bits / 8;
    if chunks.is_empty() {
        chunks.push(align * (rate / 10));
    }
    let chunks: Vec<u64> = chunks.iter().map(|c| c - c % align).collect();
    let mut rng = Lcg(seed);
    // A fetch before any audio: the queue is empty (E_POINTER).
    let mut ev = String::from("C 0 2\nG 0\n");
    let tick = 10_000_000 / 30;
    let total = (seconds * 1e7) as i64;
    let (mut audio, mut ci) = (0i64, 0usize); // audio time processed so far
    let (mut clock, mut state, mut have_clock) = (0i64, 2i32, true);
    let mut lead = 3_000_000i64;
    let mut flag = 0;
    let mut wall = 0i64;
    while wall < total {
        // Occasionally change the situation.
        let r = rng.next();
        if r > 0.96 {
            match ((rng.next() + 1.0) * 4.0) as i32 {
                0 => state = 1,                                                     // pause
                1 => state = 0,                                                     // stop
                2 => clock = (clock - 20_000_000).max(0),                           // seek back
                3 => ev += &format!("L {}\n", ((rng.next() + 1.0) * 600.0) as i64), // incl. invalid > 1000
                4 => have_clock = !have_clock,
                5 => flag ^= 1,
                6 => lead = ((rng.next() + 1.0) * 12_500_000.0) as i64,
                _ => clock += 5_000_000, // skip forward
            }
        } else if r < -0.97 {
            state = 2;
        }
        // Keep the audio ahead of the clock.
        while audio < clock + lead {
            let c = chunks[ci % chunks.len()];
            ci += 1;
            ev += "P\n";
            audio += (c / align) as i64 * 10_000_000 / rate as i64;
        }
        if have_clock {
            ev += &format!("C {clock} {state}\n");
        } else {
            ev += "N\n";
        }
        ev += &format!("G {flag}\n");
        let dt = tick + (rng.next() * 40_000.0) as i64;
        wall += dt;
        if state == 2 {
            clock += dt;
        }
    }
    fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
    fs::write(Path::new(dir).join("events.txt"), ev).map_err(|e| format!("events.txt: {e}"))?;
    Ok(true)
}

fn record(f: &Frame, channels: u16) -> Vec<u8> {
    let mut r = Vec::with_capacity(RECORD);
    r.extend_from_slice(&f.time.to_le_bytes());
    for block in [&f.spectrum_a, &f.waveform, &f.spectrum_b] {
        for ch in 0..2 {
            if ch < channels as usize {
                r.extend_from_slice(&block[ch]);
            } else {
                r.extend_from_slice(&[0; BINS]);
            }
        }
    }
    r
}

fn describe(i: usize, a: &[u8], b: &[u8]) {
    let ta = i64::from_le_bytes(a[..8].try_into().unwrap());
    let tb = i64::from_le_bytes(b[..8].try_into().unwrap());
    if ta != tb {
        println!("frame {i}: time {ta} vs port {tb}");
    }
    let names = ["spectrumA", "waveform", "spectrumB"];
    for (bi, name) in names.iter().enumerate() {
        for ch in 0..2 {
            let off = 8 + (bi * 2 + ch) * BINS;
            let (x, y) = (&a[off..off + BINS], &b[off..off + BINS]);
            let diffs: Vec<usize> = (0..BINS).filter(|&k| x[k] != y[k]).collect();
            if let Some(&k) = diffs.first() {
                let maxd = diffs.iter().map(|&k| (x[k] as i32 - y[k] as i32).abs()).max().unwrap();
                println!(
                    "frame {i}: {name}[{ch}] {} bins differ (max {maxd}), first at {k}: {} vs port {}",
                    diffs.len(),
                    x[k],
                    y[k]
                );
            }
        }
    }
}

// ---- test signals ----

/// The MSVC LCG, so signals are the same everywhere.
struct Lcg(u32);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(214013).wrapping_add(2531011);
        ((self.0 >> 8) & 0xffff) as f64 / 32768.0 - 1.0
    }
}

fn generate(args: &[String]) -> Result<bool, String> {
    let (mut rate, mut channels, mut bits, mut seconds, mut seed) = (44100u32, 2usize, 16u32, 10.0f64, 1u32);
    let mut pos = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut v = || it.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--rate" => rate = v()?.parse().map_err(|e| format!("--rate: {e}"))?,
            "--channels" => channels = v()?.parse().map_err(|e| format!("--channels: {e}"))?,
            "--bits" => bits = v()?.parse().map_err(|e| format!("--bits: {e}"))?,
            "--seconds" => seconds = v()?.parse().map_err(|e| format!("--seconds: {e}"))?,
            "--seed" => seed = v()?.parse().map_err(|e| format!("--seed: {e}"))?,
            _ => pos.push(a.clone()),
        }
    }
    let [signal, out] = &pos[..] else { return Err("gen needs SIGNAL and OUT".into()) };
    let n = (seconds * rate as f64) as usize;
    let mut rng = Lcg(seed);
    let fs = rate as f64;
    let kinds = ["noise", "sweep", "tones", "music", "clip", "silence", "impulses", "quiet"];
    let mut data = Vec::with_capacity(n * channels * bits as usize / 8);
    let mut phase = [0.0f64; 8];
    for i in 0..n {
        let t = i as f64 / fs;
        let kind = if signal == "mix" { kinds[(t / 1.5) as usize % kinds.len()] } else { signal.as_str() };
        for ch in 0..channels {
            let tau = std::f64::consts::TAU;
            let v = match kind {
                "noise" => rng.next() * 0.7,
                "sweep" => {
                    // Exponential sweep 20 Hz .. Nyquist over 4 s, channels in opposite directions.
                    let u = (t % 4.0) / 4.0;
                    let u = if ch == 1 { 1.0 - u } else { u };
                    let f = 20.0 * (fs / 2.0 / 20.0).powf(u);
                    phase[ch] += tau * f / fs;
                    0.8 * phase[ch].sin()
                }
                "tones" => {
                    let f = [55.0, 440.0, 1000.0, 3520.0, 12000.0];
                    f.iter()
                        .enumerate()
                        .map(|(k, f)| ((tau * f * t * (1.0 + 0.01 * ch as f64)).sin()) * 0.15 / (k + 1) as f64)
                        .sum()
                }
                "music" => {
                    // Kick, bass and hi-hat, roughly 120 bpm.
                    let beat = t % 0.5;
                    let kick = (-beat * 20.0).exp() * (tau * (50.0 + 100.0 * (-beat * 30.0).exp()) * beat).sin();
                    let bass =
                        0.3 * (tau * 110.0 * t).sin() * if ((t * 4.0) as usize).is_multiple_of(2) { 1.0 } else { 0.5 };
                    let hat = if (t % 0.25) < 0.02 { rng.next() * 0.3 } else { 0.0 };
                    0.6 * kick + bass + hat
                }
                "clip" => ((tau * 220.0 * t).sin() * 3.0).clamp(-1.0, 1.0),
                "silence" => 0.0,
                "impulses" => {
                    if i % 4410 == ch * 7 {
                        1.0
                    } else {
                        0.0
                    }
                }
                "quiet" => rng.next() * 0.0005 + 0.001 * (tau * 300.0 * t).sin(),
                other => return Err(format!("unknown signal {other}")),
            };
            let v = v.clamp(-1.0, 1.0);
            match bits {
                8 => data.push(((v * 127.0).round() as i32 + 128) as u8),
                16 => data.extend_from_slice(&((v * 32767.0).round() as i16).to_le_bytes()),
                _ => return Err("bits must be 8 or 16".into()),
            }
        }
    }
    fs::write(out, data).map_err(|e| format!("{out}: {e}"))?;
    Ok(true)
}
