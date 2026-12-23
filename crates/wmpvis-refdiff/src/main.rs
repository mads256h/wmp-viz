//! Replays a capture made by `harness/run.sh` through the Rust port and compares
//! the frames pixel for pixel.
//!
//! ```text
//! wmpvis-refdiff CAPTURE_DIR [--out DIR] [--frames N] [--quiet]
//! wmpvis-refdiff CAPTURE_DIR --enhanced WxH --shots F[,F..] --out DIR [--frames N]
//! ```
//! With `--enhanced`, nothing is compared: the capture is replayed in enhanced mode at
//! W×H, and frames F.. are written to DIR as `enh-F.ppm`, with the original's frame
//! (from the capture) as `orig-F.ppm`, for looking at side by side.
//! Reads `meta.txt`, `levels.raw` and `frames.raw` from the capture. With `--out`,
//! writes the port's `frames.raw` and, for the first differing frame, PPMs of the
//! reference, the port and a difference mask.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wmpvis_core::alchemy::Alchemy;
use wmpvis_core::wmp::{Ambience, Bars, Battery, Particle, Plenoptic, Spikes};
use wmpvis_core::{PlayState, Surface, TimedLevel, Visualization, gdi};

struct Args {
    capture: PathBuf,
    out: Option<PathBuf>,
    frames: Option<usize>,
    quiet: bool,
    enhanced: Option<(usize, usize)>,
    shots: Vec<usize>,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let (mut capture, mut out, mut frames, mut quiet) = (None, None, None, false);
    let (mut enhanced, mut shots) = (None, Vec::new());
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out = Some(it.next().ok_or("--out needs a value")?.into()),
            "--frames" => {
                frames = Some(it.next().ok_or("--frames needs a value")?.parse().map_err(|e| format!("--frames: {e}"))?)
            }
            "--quiet" => quiet = true,
            "--enhanced" => {
                let v = it.next().ok_or("--enhanced needs WxH")?;
                let (w, h) = v.split_once('x').ok_or("--enhanced needs WxH")?;
                enhanced = Some((w.parse().map_err(|_| "bad --enhanced")?, h.parse().map_err(|_| "bad --enhanced")?));
            }
            "--shots" => {
                shots = it
                    .next()
                    .ok_or("--shots needs F[,F..]")?
                    .split(',')
                    .map(|f| f.parse().map_err(|_| format!("bad --shots {f}")))
                    .collect::<Result<_, _>>()?
            }
            "-h" | "--help" => return Err(String::new()),
            _ if capture.is_none() && !a.starts_with('-') => capture = Some(a.into()),
            _ => return Err(format!("unexpected argument {a}")),
        }
    }
    if enhanced.is_some() && out.is_none() {
        return Err("--enhanced needs --out".into());
    }
    Ok(Args { capture: capture.ok_or("missing CAPTURE_DIR")?, out, frames, quiet, enhanced, shots })
}

/// The harness's `--paint` test pattern (`test_pattern` in harness.c).
fn test_pattern(generation: u32, surface: u32, x: usize, y: usize, w: usize, h: usize) -> u32 {
    let mut v = (x as u32)
        .wrapping_mul(0x9E3779B1)
        .wrapping_add((y as u32).wrapping_mul(0x85EBCA77))
        .wrapping_add(generation.wrapping_mul(0xC2B2AE3D))
        .wrapping_add(surface.wrapping_mul(0x27D4EB2F));
    v ^= v >> 15;
    v = v.wrapping_mul(0x2C1B3C6D);
    v ^= v >> 12;
    v = v.wrapping_mul(0x297A2D39);
    v ^= v >> 15;
    let r = (x * 255 / w) as u32 ^ (v & 0x3f);
    let g = (y * 255 / h) as u32 ^ ((v >> 8) & 0x3f);
    let b = (v >> 16) & 0xff;
    r << 16 | g << 8 | b
}

/// Fills the front, back and third surfaces, like the harness's `alchemy_paint`.
fn paint(vis: &mut Alchemy, generation: u32) {
    let (surfaces, order) = vis.render_data.surfaces_mut();
    for (k, &i) in order.iter().enumerate() {
        let s = &mut surfaces[i];
        let (w, h) = (s.width(), s.height());
        for y in 0..h {
            for (x, p) in s.row_mut(y).iter_mut().enumerate() {
                *p = test_pattern(generation, k as u32, x, y, w, h);
            }
        }
    }
}

/// Applies the harness's Alchemy-only options.
/// (At another size than its 384×288 the capture is its picture stretched, as XP's GDI
/// does; see the frame loop.)
fn alchemy_setup(vis: &mut Alchemy, meta: &HashMap<String, String>) -> Result<(), String> {
    // Mirror the harness's --cpu and --effects overrides.
    if let Some(cpu) = meta.get("cpu_mmx") {
        vis.render_data.has_mmx = cpu == "1";
        vis.render_data.has_sse = meta.get("cpu_sse").is_some_and(|v| v == "1");
    }
    if let Some(mask) = meta.get("effects_keep_mask") {
        let mask =
            u32::from_str_radix(mask.trim_start_matches("0x"), 16).map_err(|_| "meta.txt: bad effects_keep_mask")?;
        for (i, e) in vis.effects.iter_mut().enumerate() {
            if mask & (1 << i) == 0 {
                e.base_mut().kind = 0x7fff;
            }
        }
    }
    Ok(())
}

/// Applies the harness's `--set` calls (`set[0xOFF]=0xVAL -> 0xHR` lines in meta.txt,
/// in order) to Bars and Waves' settings.
fn bars_setters(b: &mut Bars, meta_text: &HashMap<String, String>) -> Result<(), String> {
    let s = &mut b.settings;
    for (off, val) in setter_calls(meta_text)? {
        let f = f32::from_bits(val);
        let i = val as i32;
        match off {
            0x20 => s.mode = i,
            0x28 => s.peaks = val as u16 != 0,
            0x30 => s.peak_hold = i,
            0x38 => s.peak_accel = f,
            0x40 => s.peak_speed = f,
            0x48 => s.bar_accel = f,
            0x50 => s.bar_speed = f,
            0x70 => s.gap = i,
            0x78 => s.bar_width = i,
            0x80 => s.gain = f,
            0x88 => s.fade_step = i,
            0x90 => s.fade = i,
            _ => return Err(format!("unsupported setter 0x{off:x}")),
        }
    }
    Ok(())
}

/// The harness's `--set` calls, `set[0xOFF]=0xVAL -> 0xHR` lines in meta.txt.
fn setter_calls(meta_text: &HashMap<String, String>) -> Result<Vec<(u32, u32)>, String> {
    let mut calls: Vec<(u32, u32)> = Vec::new();
    for (k, v) in meta_text {
        if let Some(off) = k.strip_prefix("set[0x").and_then(|k| k.strip_suffix(']')) {
            let off = u32::from_str_radix(off, 16).map_err(|_| format!("meta.txt: bad {k}"))?;
            let val = v.split(' ').next().unwrap_or("").trim_start_matches("0x");
            calls.push((off, u32::from_str_radix(val, 16).map_err(|_| format!("meta.txt: bad {k}"))?));
        }
    }
    calls.sort(); // a HashMap loses the order; tests set each property once.
    Ok(calls)
}

/// `--set` calls for Particle (see `bars_setters`).
fn particle_setters(p: &mut Particle, meta: &HashMap<String, String>) -> Result<(), String> {
    for (off, val) in setter_calls(meta)? {
        match off {
            0x20 => _ = p.set_distance(f32::from_bits(val)),
            0x28 => p.settings.gravity = f32::from_bits(val),
            0x30 => p.settings.initial_speed = f32::from_bits(val),
            0x38 => p.set_rotation(2, val as u16 != 0),
            0x40 => p.set_rotation(0, val as u16 != 0),
            0x48 => p.set_rotation(1, val as u16 != 0),
            _ => return Err(format!("unsupported setter 0x{off:x}")),
        }
    }
    Ok(())
}

/// `--set` calls for Spikes (see `bars_setters`).
fn spikes_setters(s: &mut Spikes, meta: &HashMap<String, String>) -> Result<(), String> {
    for (off, val) in setter_calls(meta)? {
        match off {
            0x30 => s.settings.dots = val != 0,
            0x38 => s.settings.decay = f32::from_bits(val),
            _ => return Err(format!("unsupported setter 0x{off:x}")),
        }
    }
    Ok(())
}

/// `states=F:S,..` (harness `--states`): from frame F on, the play state is S.
fn parse_states(meta: &HashMap<String, String>) -> Result<Vec<(usize, PlayState)>, String> {
    let Some(v) = meta.get("states") else { return Ok(Vec::new()) };
    v.split(',')
        .map(|e| {
            let (f, s) = e.split_once(':').ok_or(format!("bad states {v}"))?;
            let f = f.parse().map_err(|_| format!("bad states {v}"))?;
            let s = match s {
                "0" => PlayState::Stopped,
                "1" => PlayState::Paused,
                "2" => PlayState::Playing,
                _ => return Err(format!("bad states {v}")),
            };
            Ok((f, s))
        })
        .collect()
}

/// `switch=F:P,..` (harness `--switch`): `SetCurrentPreset(P)` before frame F.
fn parse_switches(meta: &HashMap<String, String>) -> Result<Vec<(usize, usize)>, String> {
    let Some(v) = meta.get("switch") else { return Ok(Vec::new()) };
    v.split(',')
        .map(|e| {
            let (f, p) = e.split_once(':').ok_or(format!("bad switch {v}"))?;
            Ok((f.parse().map_err(|_| format!("bad switch {v}"))?, p.parse().map_err(|_| format!("bad switch {v}"))?))
        })
        .collect()
}

/// `resolution=F:R,..` (harness `--resolution`): Battery's `SetResolution(R)` before
/// frame F, after that frame's switches.
fn parse_resolutions(meta: &HashMap<String, String>) -> Result<Vec<(usize, usize)>, String> {
    let Some(v) = meta.get("resolution") else { return Ok(Vec::new()) };
    v.split(',')
        .map(|e| {
            let (f, r) = e.split_once(':').ok_or(format!("bad resolution {v}"))?;
            Ok((
                f.parse().map_err(|_| format!("bad resolution {v}"))?,
                r.parse().map_err(|_| format!("bad resolution {v}"))?,
            ))
        })
        .collect()
}

fn state_at(states: &[(usize, PlayState)], f: usize) -> PlayState {
    states.iter().rfind(|(from, _)| f >= *from).map_or(PlayState::Playing, |s| s.1)
}

fn read_meta(dir: &Path) -> Result<HashMap<String, String>, String> {
    let text = fs::read_to_string(dir.join("meta.txt")).map_err(|e| format!("meta.txt: {e}"))?;
    Ok(text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_owned(), v.to_owned())).collect())
}

fn meta_num<T: std::str::FromStr>(m: &HashMap<String, String>, k: &str) -> Result<T, String> {
    m.get(k).ok_or(format!("meta.txt has no {k}"))?.parse().map_err(|_| format!("meta.txt: bad {k}"))
}

fn write_ppm(path: &Path, w: usize, h: usize, px: impl Iterator<Item = u32>) -> std::io::Result<()> {
    let mut buf = format!("P6\n{w} {h}\n255\n").into_bytes();
    for p in px {
        buf.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
    }
    fs::write(path, buf)
}

/// The visualization under test, set up like the harness set up the original.
enum Vis {
    Alchemy(Box<Alchemy>),
    Bars(Box<Bars>),
    Spikes(Box<Spikes>),
    Particle(Box<Particle>),
    Plenoptic(Box<Plenoptic>),
    Ambience(Box<Ambience>),
    Battery(Box<Battery>),
}

impl Vis {
    fn get(&mut self) -> &mut dyn Visualization {
        match self {
            Vis::Alchemy(v) => v.as_mut(),
            Vis::Bars(v) => v.as_mut(),
            Vis::Spikes(v) => v.as_mut(),
            Vis::Particle(v) => v.as_mut(),
            Vis::Plenoptic(v) => v.as_mut(),
            Vis::Ambience(v) => v.as_mut(),
            Vis::Battery(v) => v.as_mut(),
        }
    }
}

fn run(args: Args) -> Result<bool, String> {
    let meta = read_meta(&args.capture)?;
    let name = meta.get("vis").map(String::as_str).unwrap_or("");
    let (w, h): (usize, usize) = (meta_num(&meta, "width")?, meta_num(&meta, "height")?);
    let seed: u32 = meta_num(&meta, "seed")?;
    let fps: f64 = meta_num(&meta, "fps")?;
    let levels = fs::read(args.capture.join("levels.raw")).map_err(|e| format!("levels.raw: {e}"))?;
    let reference = fs::read(args.capture.join("frames.raw")).map_err(|e| format!("frames.raw: {e}"))?;
    let frame_bytes = w * h * 4;
    let mut n = (levels.len() / TimedLevel::RAW_LEN).min(reference.len() / frame_bytes);
    if let Some(f) = args.frames {
        n = n.min(f);
    }

    let preset: i32 = meta_num(&meta, "preset")?;
    let mut vis = match name {
        "alchemy" => Vis::Alchemy(Box::new(Alchemy::new(seed))),
        "bars" => {
            let mut b = Bars::new(w, h);
            b.media_info(meta_num(&meta, "channels").unwrap_or(2)); // MediaInfo(channels, 44100, ...)
            if preset >= 0 && !b.set_preset(preset) {
                return Err(format!("bad preset {preset}"));
            }
            bars_setters(&mut b, &meta)?;
            Vis::Bars(Box::new(b))
        }
        "spikes" => {
            let mut s = Spikes::new(w, h);
            s.media_info(meta_num(&meta, "channels").unwrap_or(2));
            if preset >= 0 && !s.set_preset(preset) {
                return Err(format!("bad preset {preset}"));
            }
            spikes_setters(&mut s, &meta)?;
            Vis::Spikes(Box::new(s))
        }
        "particle" => {
            let mut p = Particle::new(w, h);
            p.media_info(meta_num(&meta, "channels").unwrap_or(2));
            if preset >= 0 && !p.set_preset(preset) {
                return Err(format!("bad preset {preset}"));
            }
            particle_setters(&mut p, &meta)?;
            Vis::Particle(Box::new(p))
        }
        "plenoptic" => {
            // Compared at the internal resolution, where StretchDIBits copies 1:1.
            if (w, h) != (256, 192) {
                return Err("plenoptic captures must be 256x192".into());
            }
            let mut p = Plenoptic::new();
            p.media_info(meta_num(&meta, "channels").unwrap_or(2));
            if preset >= 0 && !p.set_preset(preset) {
                return Err(format!("bad preset {preset}"));
            }
            Vis::Plenoptic(Box::new(p))
        }
        "ambience" => {
            if (w, h) != (256, 192) {
                return Err("ambience captures must be 256x192".into());
            }
            let mut a = Ambience::new();
            a.set_time(seed); // the hooked time() that Random seeds rand() with
            a.media_info(meta_num(&meta, "channels").unwrap_or(2));
            if preset >= 0 && !a.set_preset(preset) {
                return Err(format!("bad preset {preset}"));
            }
            Vis::Ambience(Box::new(a))
        }
        "battery" => {
            // (It renders at its own size, from --resolution or 384×288, and stretches
            // that into the capture's rectangle: see the frame loop.)
            // FinalConstruct: srand(time()), with the hooked time().
            let mut b = Battery::with_rand_state(seed);
            // The machine's memory decides Randomization's transitions (newer harness
            // captures record it; older ones come from a host with plenty).
            if let (Ok(t), Ok(a)) = (meta_num::<u64>(&meta, "mem_total_phys"), meta_num::<u64>(&meta, "mem_avail_phys"))
            {
                b.set_memory(t, a);
            }
            if preset >= 0 && !b.set_preset(preset) {
                return Err(format!("preset {preset} is not ported"));
            }
            Vis::Battery(Box::new(b))
        }
        _ => return Err(format!("unsupported visualization {name:?}")),
    };
    if let Vis::Alchemy(a) = &mut vis {
        alchemy_setup(a, &meta)?;
    }
    if let Some((ew, eh)) = args.enhanced {
        vis.get().resize(ew, eh);
        if !vis.get().set_enhanced(true) {
            return Err(format!("{name} has no enhanced mode yet"));
        }
    }
    let repeat_every: usize =
        meta.get("repeat_every").map(|_| meta_num(&meta, "repeat_every")).transpose()?.unwrap_or(0);
    let states = parse_states(&meta)?;
    let switches = parse_switches(&meta)?;
    let resolutions = parse_resolutions(&meta)?;
    let paint_every: usize = meta.get("paint").map(|_| meta_num(&meta, "paint")).transpose()?.unwrap_or(0);
    if let Some(out) = &args.out {
        fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    }
    // Alchemy's zoom rectangle (BassBounce), which the frames can't show.
    let zoom_ref = fs::read(args.capture.join("zoom.raw")).ok();
    let mut zoom_diffs = 0usize;
    let mut ours = vec![0u8; frame_bytes];
    let mut all_ours = Vec::new();
    let (mut identical, mut first_diff) = (0usize, None);
    let (mut stretched, mut n_stretched) = (None::<Surface>, 0usize);
    for f in 0..n {
        let raw = &levels[f * TimedLevel::RAW_LEN..][..TimedLevel::RAW_LEN];
        let tf = if repeat_every > 0 && f > 0 && f % repeat_every == 0 { f - 1 } else { f };
        let tl = TimedLevel::from_raw(raw, state_at(&states, f), (tf as f64 * 10_000_000.0 / fps) as i64);
        if let Vis::Alchemy(a) = &mut vis
            && paint_every > 0
            && f >= 1
            && (f - 1) % paint_every == 0
        {
            paint(a, ((f - 1) / paint_every) as u32);
        }
        if let Vis::Plenoptic(p) = &mut vis {
            // The harness's GetTickCount.
            p.set_clock(1_000_000 + (f as f64 * 1000.0 / fps) as u32);
        }
        for &(_, p) in switches.iter().filter(|(from, _)| *from == f) {
            if !vis.get().select_preset(p) {
                return Err(format!("frame {f}: preset {p} is not ported"));
            }
        }
        for &(_, r) in resolutions.iter().filter(|(from, _)| *from == f) {
            if !vis.get().set_resolution(r) {
                return Err(format!("frame {f}: bad resolution {r}"));
            }
        }
        vis.get().render(&tl);
        if args.enhanced.is_some() {
            if args.shots.contains(&f) {
                let out = args.out.as_ref().unwrap();
                let fr = vis.get().frame();
                write_ppm(&out.join(format!("enh-{f}.ppm")), fr.width(), fr.height(), fr.pixels().iter().copied())
                    .map_err(|e| format!("enh-{f}.ppm: {e}"))?;
                let r = &reference[f * frame_bytes..][..frame_bytes];
                let px = r.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b) & 0xffffff);
                write_ppm(&out.join(format!("orig-{f}.ppm")), w, h, px).map_err(|e| format!("orig-{f}.ppm: {e}"))?;
            }
            continue;
        }
        // At another size than the capture's rectangle the original stretches its
        // picture into it with StretchBlt (COLORONCOLOR): as XP's GDI does.
        let fr = vis.get().frame();
        if (fr.width(), fr.height()) != (w, h) {
            stretched.get_or_insert_with(|| Surface::new(w, h));
            let st = stretched.as_mut().unwrap();
            gdi::stretch_blt(fr, [0, 0, fr.width(), fr.height()], st.pixels_mut(), w, h);
            st.write_bgrx(&mut ours);
            n_stretched += 1;
        } else {
            fr.write_bgrx(&mut ours);
        }
        if let (Some(z), Vis::Alchemy(a)) = (&zoom_ref, &vis) {
            let theirs: Vec<i32> =
                z[f * 16..][..16].as_chunks::<4>().0.iter().map(|b| i32::from_le_bytes(*b)).collect();
            if theirs != a.render_data.zoom_rect {
                if !args.quiet && zoom_diffs < 10 {
                    println!("frame {f}: zoom rect {:?}, original {theirs:?}", a.render_data.zoom_rect);
                }
                zoom_diffs += 1;
            }
        }
        let theirs = &reference[f * frame_bytes..][..frame_bytes];
        // Compare RGB only: the X byte is undefined in the original's surfaces.
        let diff =
            ours.as_chunks::<4>().0.iter().zip(theirs.as_chunks::<4>().0).filter(|(a, b)| a[..3] != b[..3]).count();
        if diff == 0 {
            identical += 1;
        } else {
            if !args.quiet && first_diff.is_none_or(|d| f < d + 10) {
                println!("frame {f}: {diff} of {} pixels differ", w * h);
            }
            if first_diff.is_none() {
                first_diff = Some(f);
                if let Some(out) = &args.out {
                    let px = |b: &[u8]| {
                        b.as_chunks::<4>()
                            .0
                            .iter()
                            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], 0]))
                            .collect::<Vec<_>>()
                    };
                    let (a, b) = (px(theirs), px(&ours));
                    let io = |e: std::io::Error| e.to_string();
                    write_ppm(&out.join(format!("diff{f:05}_ref.ppm")), w, h, a.iter().copied()).map_err(io)?;
                    write_ppm(&out.join(format!("diff{f:05}_port.ppm")), w, h, b.iter().copied()).map_err(io)?;
                    write_ppm(
                        &out.join(format!("diff{f:05}_mask.ppm")),
                        w,
                        h,
                        a.iter().zip(&b).map(|(x, y)| if x == y { 0 } else { 0xffffff }),
                    )
                    .map_err(io)?;
                }
            }
        }
        if args.out.is_some() {
            all_ours.extend_from_slice(&ours);
        }
    }
    if args.enhanced.is_some() {
        println!("{n} frames rendered in enhanced mode, {} written", args.shots.len());
        return Ok(true);
    }
    if let Some(out) = &args.out {
        fs::write(out.join("frames.raw"), &all_ours).map_err(|e| format!("frames.raw: {e}"))?;
    }
    println!(
        "{identical}/{n} frames identical{}{}{}",
        if n_stretched > 0 { format!(" ({n_stretched} stretched as XP's StretchBlt)") } else { String::new() },
        first_diff.map(|f| format!(", first difference at frame {f}")).unwrap_or_default(),
        if zoom_ref.is_some() { format!(", zoom rect differs in {zoom_diffs}") } else { String::new() }
    );
    Ok(n > 0 && identical == n && zoom_diffs == 0)
}

fn main() -> ExitCode {
    match parse_args() {
        Err(e) => {
            if !e.is_empty() {
                eprintln!("error: {e}");
            }
            eprintln!("usage: wmpvis-refdiff CAPTURE_DIR [--out DIR] [--frames N] [--quiet]");
            ExitCode::from(2)
        }
        Ok(args) => match run(args) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::from(2)
            }
        },
    }
}
