# wmp-viz

**The visualizations of Windows Media Player 9, reverse engineered and rewritten in Rust,
pixel for pixel.** All seven — Alchemy, Ambience, Bars and Waves, Battery, Particle, Plenoptic
and Spikes — with every preset, running natively on Linux, Windows and macOS and in the
browser through WebAssembly.

### ▶ [Try it in your browser](https://madsmogensen.dk/wmp-viz/) — nothing to install

Play a file, share a tab, or use the microphone; press **V** for the next visualization,
**P** for the next preset, **E** for enhanced mode.

<p align="center"><img src="docs/screenshots/battery.webp" width="640" alt="Battery (cottonstar) in enhanced mode, animated"></p>

## Pixel-perfect

The port draws **exactly** what the original DLLs draw, down to the last pixel of every frame.
That is the project's first rule, and it is checked, not assumed:

- A **reference harness** (`harness/`) loads the original `wmp.dll` and `mpvis.dll` under Wine,
  pins everything that could vary (the clock, `time()`, the C runtime's `rand()`, the x87
  control word, the audio input) and records every frame they render. `wmpvis-refdiff`
  replays the same input through the Rust port and compares the frames byte for byte.
- **182 reference captures, 128 894 frames**, covering every visualization, every preset,
  Battery's three render sizes, preset and size switches mid-run, pause and stop, mono input
  and the property settings: all identical.
- The same captures replayed on a **real Windows XP** (VirtualBox, `harness/xp_check.py`)
  against the real DLLs, C runtime, GDI and DirectDraw: all identical. This settled what Wine
  could not show — XP's `StretchBlt` picks other source pixels than Wine's, and Battery's
  Randomization only blends between movements on machines with 500 MB of RAM or more. The
  port models both.
- The **audio analysis** is WMP9's own: the player's Spectrum Analyzer DMO ported bit for bit
  (`wmpvis_core::sa`), verified frame for frame against `wmp.dll` over seven sample rates,
  mono, 8-bit and many buffer sizes. Visualizations get the same spectrum and waveform they got
  inside the player.
- Floating point follows the original's x87 code: 53-bit precision, MSVC's `_ftol`, and
  `fsin`/`fcos`/`fpatan` modelled to the bit where libm differs (`wmpvis_core::x87`).
  Alchemy's effect scheduler matches the original's `rand()` call trace over 9000 frames.

Below, the original renderers' own pictures (at their internal size, enlarged by whole
pixels), rendered by the port:

| | |
|:-:|:-:|
| ![Alchemy](docs/screenshots/original/alchemy.png) **Alchemy** (mpvis.dll) | ![Ambience](docs/screenshots/original/ambience.png) **Ambience** — Falloff |
| ![Bars and Waves](docs/screenshots/original/bars.png) **Bars and Waves** — Fire Storm | ![Battery](docs/screenshots/original/battery.png) **Battery** — cottonstar |
| ![Particle](docs/screenshots/original/particle.png) **Particle** | ![Plenoptic](docs/screenshots/original/plenoptic.png) **Plenoptic** — Flame |
| ![Spikes](docs/screenshots/original/spikes.png) **Spikes** — Spike | |

| visualization | presets |
|---|---|
| Alchemy | one endless cycle of effects (Shift, WonderWave, SuperStar, AtomBalls, BassBounce) |
| Ambience | Random, Swirl, Warp, Anon, Falloff, Water, Bubble, Dizzy, Windmill, Niagara, Blender, X Marks the Spot, Down the Drain, Thingus |
| Bars and Waves | Bars, Ocean Mist, Fire Storm, Scope |
| Battery | Randomization and the 25 stock presets (recovered from a real install's registry), at 256×192, 384×288 and 512×384 |
| Particle | Particle, Rotating Particle |
| Plenoptic | Random, Smokey Circles, Smokey Lines, Vox, Flame, Fountain, Spyro |
| Spikes | Spike, Amoeba |

How each one works is written up in [`docs/re/`](docs/re/), with addresses into the DLLs.

## Enhancements

Everything below is **opt-in**. With enhancements off (the default) the output is the
original's, pixel for pixel; the regression captures are re-run after every change.

### Enhanced mode (key E)

The original visualizations draw at 256×192 or 384×288 and are stretched to the window.
Enhanced mode draws at the window's **real resolution** instead, with everything scaled so it
keeps the **same proportions and visual weight** as the original: lines, dots and bars become
anti-aliased shapes at full precision, the feedback effects (Battery's movements, Ambience's
warps, Plenoptic's and Alchemy's blurs and shifts) run at full resolution, and a widescreen
window gets more picture rather than a stretched one. It uses the same random numbers, so it
is the same visualization, just sharp.

Same Battery frame, left: the original stretched to a 1280×720 window, right: enhanced mode.

<p align="center"><img src="docs/screenshots/compare.webp" width="800" alt="Battery: original stretched (left) and enhanced (right)"></p>

| | |
|:-:|:-:|
| ![Alchemy](docs/screenshots/enhanced/alchemy.webp) **Alchemy** | ![Ambience](docs/screenshots/enhanced/ambience.webp) **Ambience** — Falloff |
| ![Bars and Waves](docs/screenshots/enhanced/bars.webp) **Bars and Waves** — Fire Storm | ![Battery](docs/screenshots/enhanced/battery.webp) **Battery** — cottonstar |
| ![Particle](docs/screenshots/enhanced/particle.webp) **Particle** | ![Plenoptic](docs/screenshots/enhanced/plenoptic.webp) **Plenoptic** — Flame |
| ![Spikes](docs/screenshots/enhanced/spikes.webp) **Spikes** — Spike | |

Enhanced mode also fixes the clear bugs the port otherwise reproduces on purpose (for example
Spikes' colour wrapping below zero, Particle's off-centre picture, Bars skipping its first
frame) and gives every visualization spectrum bins 21.5 Hz apart whatever the sample rate.
Every quirk and dormant feature found in the binaries is listed in
[`docs/re/enhancements.md`](docs/re/enhancements.md).

### Unlocked frame rate (key U)

The originals run at 30 frames a second. With enhanced mode on, *unlocked* renders at the
display's refresh rate (60, 144 Hz, …) with each frame a fraction of a step, so motion is smooth
and **nothing runs faster** than in the original.

### On the GPU, still exact

Presentation and enhanced mode's full-frame passes run in compute shaders (wgpu natively,
WebGPU in the browser), with integer arithmetic designed to give **exactly** the CPU's pixels;
tests read frames back and compare them on NVIDIA, AMD, lavapipe, Windows' WARP and
SwiftShader. At 1440p on one CPU thread a Battery frame drops from 27.7 ms to 4.4 ms, Alchemy's
from 63.6 ms to 10.9 ms. The app and the page self-test the GPU at start and fall back to the
CPU if it differs.

### Parameter panel and your own presets (key O)

Every visualization's settings can be edited live: Bars and Waves', Spikes' and Particle's
properties, Battery's movement, effects and palette, Ambience's and Plenoptic's per-preset
numbers, Alchemy's effect schedule. Edits can be saved as presets of your own (a config file
in the app, the browser's storage on the page). The defaults are the original's.

## Download

- **Browser:** [madsmogensen.dk/wmp-viz](https://madsmogensen.dk/wmp-viz/) (with WebGPU where the
  browser has it; otherwise WebGL 2 and the CPU, on all its cores).
- **Desktop app:** every CI run builds `wmpvis` for Linux (x86-64), Windows (x86-64) and macOS
  (universal) — see the artifacts of the latest successful
  [Build](https://github.com/mads256h/wmp-viz/actions/workflows/build.yml) run on `master`.

The app shows whatever your computer is playing (it captures the output device's loopback,
read-only) or, with `--mic`, the microphone. Linux (PulseAudio or PipeWire) is tested; the
Windows (WASAPI loopback) and macOS (CoreAudio, 14.6+) capture paths are written but untested.

```
wmpvis --vis battery --enhanced --unlocked
```

Keys: **V** next visualization · **P** next preset · **R** Battery's render size · **E**
enhanced mode · **U** unlocked frame rate · **O** parameter panel · **F**/**F11**/double click
fullscreen · **Esc** leave fullscreen · **Q** quit. `wmpvis --help` lists every option. The
page takes the same keys, and settings in the URL (`?vis=battery&preset=4&enhanced=1&unlocked=1`).

## Building

With [Nix](https://nixos.org) (flakes) everything is pinned; run the commands below inside
`nix develop`:

```sh
cargo build --release                       # target/release/wmpvis and the tools
cargo run --release -p wmpvis-app           # the desktop app
cargo test --release                        # unit tests, enhanced-mode goldens, GPU tests
web/build.sh && python3 -m http.server -d web 8000    # the web page on http://localhost:8000
```

Without Nix: a stable Rust toolchain (plus `rustup target add wasm32-unknown-unknown` for the
page); on Linux also `pkg-config` and the ALSA headers (`libasound2-dev` on Debian/Ubuntu),
which is what CI installs. The core (`wmpvis-core`) has no dependencies and no platform code.

| crate | what |
|---|---|
| `wmpvis-core` | the visualizations, the audio analysis, enhanced mode; deterministic, no platform dependencies |
| `wmpvis-app` | the desktop app (winit, wgpu, cpal, egui) |
| `wmpvis-gpu` | presentation and enhanced mode's passes on the GPU, exactly the CPU's pixels |
| `wmpvis-web` | WebAssembly build of the core, used by `web/` |
| `wmpvis-refdiff` | replays reference captures through the port and compares them; benchmarks and fuzzers |

More detail (the app's internals, audio capture per platform, porting rules) is in
[`crates/README.md`](crates/README.md); the project's history and milestones in
[`PLAN.md`](PLAN.md).

The screenshots above are rendered by the port itself from a fixed test signal:
`docs/screenshots/make.sh` regenerates them.

## Reverse engineering and the reference harness

You only need this to check the port against the originals or to continue the reverse
engineering. The original binaries are **not** in this repository and never will be; bring your
own copy.

### The original binaries

Put them in `wmp/` (gitignored). From **Windows Media Player 9 Series for Windows XP**
(version 9.00.00.4503):

| file | contains | needed for |
|---|---|---|
| `wmp.dll` | the player core: Ambience, Bars and Waves, Battery, Particle, Plenoptic, Spikes, and the Spectrum Analyzer DMO | the harness, `sa_harness` |
| `mpvis.dll` | Alchemy (internally "Tolerance") | the harness |
| `msvcrt.dll` | optional: XP SP3's C runtime (7.0.2600.5512); without it Wine's is used, which gave identical frames | the harness |

They come from a Windows XP installation with WMP9 (or WMP9's installer). To check you have the
same builds as the captures here:

```
1a7f6a5f98d037fbef75a8717e3641432b1e6a59e12b343f80970a3bbbb34a98  wmp.dll
1331821c29150e3dc3e0765c308a0020ef0d0e9c3b6a82c2c8c77590c24814ba  mpvis.dll
8619d345c864cd8ea704efaa0a391f5f31aa56bb6d30f62fc60f465873cc1bf9  msvcrt.dll  (XP SP3)
```

**Symbols.** Microsoft's public symbol server had `mpvis.pdb` (public symbols: every function
and vtable named): RSDS GUID `316330B5-B964-45F7-B02C-09E368A4D3D3`, age 2, SHA-256
`2191566757c97c639479e1a36ce3436068026fd719177dce1020c515fd517af7`; it is no longer served
there. `tools/pdb2names.py` turns it into [`docs/re/mpvis_symbols.tsv`](docs/re/mpvis_symbols.tsv),
which is committed, so you do not need the PDB itself. There is no public `wmp.pdb`; the
`wmp.dll` visualizations were reversed without symbols. Ghidra (through REA) was the
decompiler; `nix develop` provides its JDK.

**Battery's stock presets** live in the registry, not the DLL. They are compiled into the port
(`crates/wmpvis-core/src/wmp/battery/presets.rs`); for the harness, export
`HKCU\Software\Microsoft\MediaPlayer` from a real WMP9 install to `wmp/mediaplayer.reg` and run
`harness/import-battery-presets.sh` once.

### Capturing and comparing

The harness is a 32-bit Windows program (built with mingw) run under Wine; `nix develop` has
both.

```sh
harness/run.sh captures/alchemy --vis alchemy --frames 300        # record the original
target/release/wmpvis-refdiff captures/alchemy                     # compare the port with it
harness/run.sh captures/bat-p3 --vis battery --preset 3 --frames 600
target/release/wmpvis-refdiff captures/bat-p3 --enhanced 1280x720 --shots 100,300 --out shots/
```

A capture holds the frames, the exact audio input and every option, so it replays the same
anywhere. [`harness/README.md`](harness/README.md) documents all options (presets, play states,
preset and size switches, property settings, Alchemy's CPU paths and single effects, `rand()`
traces), how the DLLs' internals are reached, and the other harnesses:

- `harness/sa_suite.sh` — the audio analysis against `wmp.dll`'s DMO (30 cases, seconds);
- `harness/xp_check.py` — replays captures on a real Windows XP in VirtualBox;
- `harness/wmpdbg.c` — traces the real player under a small debugger.

Other tools: `paramfuzz` (random parameter values while switching presets, sizes and modes),
`visbench` (frame times), `gpudiff` (GPU passes against the CPU on any adapter).

## License and disclaimer

GPL-3.0 ([`LICENSE`](LICENSE)). This is an independent reimplementation for preservation and
study; it contains no Microsoft code or assets. Windows Media Player is a trademark of
Microsoft, which has nothing to do with this project.
