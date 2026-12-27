//! Saves enhanced-mode frames of every visualization and preset, for comparing two
//! versions of the port by eye (e.g. before and after a change to enhanced output):
//!
//!     snaps DIR [WxH] [--frames 120,300] [--vis ID] [--preset P] [--original]
//!
//! Each preset starts fresh (seed 7) and is fed `wmpvis_core::synth`; frames are
//! written as `DIR/ID-pP-fF.ppm`. `--original` renders the original instead, in a
//! window of that size: the frame is the visualization's own picture (Battery's,
//! Ambience's, Plenoptic's and Alchemy's are their internal size), as the DLL drew
//! it. The README's screenshots come from here (`docs/screenshots/make.sh`).

use std::io::Write;
use std::path::Path;
use wmpvis_core::catalog::Kind;
use wmpvis_core::synth;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut dir = None;
    let (mut w, mut h) = (960usize, 540usize);
    let mut frames = vec![120usize, 300];
    let mut only = None;
    let mut preset = None;
    let mut original = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--frames" => {
                frames = args
                    .next()
                    .ok_or("--frames N,M")?
                    .split(',')
                    .map(|v| v.parse().map_err(|_| "bad --frames"))
                    .collect::<Result<_, _>>()?
            }
            "--vis" => only = Some(args.next().ok_or("--vis ID")?),
            "--preset" => preset = Some(args.next().and_then(|v| v.parse::<usize>().ok()).ok_or("--preset N")?),
            "--original" => original = true,
            s if s.contains('x') && s.split('x').all(|v| v.parse::<usize>().is_ok()) => {
                let v: Vec<usize> = s.split('x').map(|v| v.parse().unwrap()).collect();
                (w, h) = (v[0], v[1]);
            }
            s => dir = Some(s.to_string()),
        }
    }
    let dir = dir.ok_or("usage: snaps DIR [WxH] [--frames 120,300] [--vis ID] [--preset P] [--original]")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let last = frames.iter().copied().max().unwrap_or(0);
    let levels = synth::levels(last + 1);
    for kind in Kind::ALL {
        if only.as_deref().is_some_and(|o| o != kind.id()) {
            continue;
        }
        let presets = kind.create(7, 0).preset_names().len().max(1);
        for p in 0..presets {
            if preset.is_some_and(|q| q != p) {
                continue;
            }
            let mut v = kind.create(7, p);
            if !original && !v.set_enhanced(true) {
                break;
            }
            v.resize(w, h);
            v.select_preset(p);
            for (f, tl) in levels.iter().enumerate() {
                v.render(tl);
                if frames.contains(&f) {
                    let fr = v.frame();
                    let path = Path::new(&dir).join(format!("{}-p{p}-f{f}.ppm", kind.id()));
                    write_ppm(&path, fr.width(), fr.height(), fr.pixels()).map_err(|e| e.to_string())?;
                }
            }
        }
    }
    Ok(())
}

fn write_ppm(path: &Path, w: usize, h: usize, px: &[u32]) -> std::io::Result<()> {
    let mut out = Vec::with_capacity(w * h * 3 + 20);
    write!(out, "P6\n{w} {h}\n255\n")?;
    for &p in px {
        out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
    }
    std::fs::write(path, out)
}
