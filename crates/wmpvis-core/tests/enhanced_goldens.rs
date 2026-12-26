//! Enhanced mode's output, pinned: every visualization and preset at a wide, a tall
//! and an odd size, fed `synth::levels`. Each runs at least `MIN_CHUNKS` chunks of
//! `CHUNK` frames, moving to the next preset at each chunk while there are any; each
//! chunk's frames are hashed (FNV-1a 64 over the size and pixels) and compared with
//! `enhanced-goldens.txt`. Optimizations must keep
//! these; a deliberate change re-blesses them: `WMPVIS_BLESS=1 cargo test --release
//! --test enhanced_goldens`.
//!
//! Only on x86-64 Linux: enhanced mode's geometry uses the platform's `sin`/`cos`/
//! `atan2`, which other maths libraries round differently.

use std::fmt::Write as _;
use wmpvis_core::catalog::Kind;
use wmpvis_core::synth;

const SIZES: [(usize, usize); 3] = [(960, 540), (405, 720), (641, 361)];
const CHUNK: usize = 40;
const MIN_CHUNKS: usize = 10;
const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/enhanced-goldens.txt");

struct Fnv(u64);
impl Fnv {
    fn eat(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
    }
}

fn hashes() -> String {
    let presets_max = 64;
    let levels = synth::levels(CHUNK * presets_max);
    let mut out = String::new();
    for kind in Kind::ALL.into_iter().filter(|k| *k != Kind::Scope) {
        for (w, h) in SIZES {
            let mut v = kind.create(7, 0);
            if !v.set_enhanced(true) {
                continue;
            }
            v.resize(w, h);
            let mut f = 0;
            let presets = v.preset_names().len().clamp(1, presets_max);
            for c in 0..presets.max(MIN_CHUNKS) {
                if c < presets {
                    v.select_preset(c);
                }
                let p = v.current_preset();
                let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
                for _ in 0..CHUNK {
                    v.render(&levels[f]);
                    f += 1;
                    let s = v.frame();
                    hash.eat(&(s.width() as u32).to_le_bytes());
                    hash.eat(&(s.height() as u32).to_le_bytes());
                    for &px in s.pixels() {
                        hash.eat(&px.to_le_bytes());
                    }
                }
                writeln!(out, "{} {w}x{h} c{c:02} p{p:02} {:016x}", kind.id(), hash.0).unwrap();
            }
        }
    }
    out
}

#[test]
#[cfg_attr(not(all(target_os = "linux", target_arch = "x86_64")), ignore = "pinned on x86-64 Linux")]
fn enhanced_output_is_unchanged() {
    let now = hashes();
    if std::env::var_os("WMPVIS_BLESS").is_some() {
        std::fs::write(FILE, &now).unwrap();
        return;
    }
    let want = std::fs::read_to_string(FILE).expect("enhanced-goldens.txt (bless with WMPVIS_BLESS=1)");
    let diff: Vec<String> =
        want.lines().zip(now.lines()).filter(|(a, b)| a != b).map(|(a, b)| format!("  was {a}\n  now {b}")).collect();
    assert!(
        diff.is_empty() && want.lines().count() == now.lines().count(),
        "{} of {} runs changed:\n{}",
        diff.len(),
        want.lines().count(),
        diff.join("\n")
    );
}
