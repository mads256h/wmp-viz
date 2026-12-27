# Rust port

| crate | what |
|---|---|
| `wmpvis-core` | the visualizations: deterministic, no platform dependencies; enhanced mode's passes recorded (`record`) and planned for a GPU (`plan`, with the WGSL shaders) |
| `wmpvis-web` | WebAssembly build of the core with a plain C ABI; used by `web/`, which replays the plans with WebGPU (`web/gpu.js`). Built twice (`web/build.sh`): single-threaded, and for `wasm32-wasip1-threads` with the CPU's work on web workers where the page is cross-origin isolated (`web/wasm.js`, `web/sw.js`, `wmpvis_core::par`) |
| `wmpvis-app` | desktop app (`wmpvis`): captures the audio that is playing and shows a visualization in a window |
| `wmpvis-gpu` | puts a frame on screen with wgpu: XP's `StretchBlt` pick in a shader, the same pixels as `wmpvis_core::present` (a test reads them back); replays enhanced mode's plans in compute shaders, exactly as the CPU does (`gpudiff` compares them on any adapter, `gpubench` times them) |
| `wmpvis-refdiff` | replays a `harness/run.sh` capture through the port and diffs the frames |

Everything below runs inside `nix develop`.

```sh
cargo test                                   # unit tests + reference tests (those skip without captures)
web/build.sh && python3 -m http.server -d web 8000    # then open http://localhost:8000
cargo run --release -p wmpvis-app            # desktop app; --help for options, --list-devices for inputs

# Reference checks against the original DLL (needs wmp/mpvis.dll):
harness/run.sh captures/rand-trace --frames 9000 --trace-rand   # input for the scheduler trace test
harness/run.sh captures/alchemy --frames 300
cargo run --release -p wmpvis-refdiff -- captures/alchemy --out captures/alchemy-port
```

## Desktop app

`wmpvis` uses winit (window, input), wgpu (`wmpvis-gpu`: puts the rendered frame
on screen, scaled in a shader; softbuffer on the CPU when there is no usable GPU,
or with `--cpu-present`; the pixels are the same) and cpal (audio), so it is meant
to build for Linux, macOS and Windows. It takes the fast GPU by default;
`WGPU_POWER_PREF=low` picks an integrated one, `WGPU_BACKEND` a backend.
Where the adapter has compute shaders and passes a short self-test against the
CPU (`wmpvis_gpu::check::selftest`, at start), enhanced Battery's, Ambience's, Plenoptic's and Alchemy's passes run on the
GPU (`[enhanced, GPU]` in the title); `--cpu-passes` keeps them on the CPU.
`--unlocked` (key U), with enhanced mode, renders at the monitor's refresh rate
(vsync) instead of 30 fps, with motion at the original's speed (`, unlocked` and
the measured fps in the title; see `docs/re/enhancements.md`).
The parameter panel (key O, or `--panel`; egui, on the GPU path only) edits the
visualization's settings (`wmpvis_core::params`): Bars and Waves', Spikes' and
Particle's property settings, and Battery's components (its movement, the effects
before and after it, their `dbl1`..`dbl8`, the palette lock; editing Randomization
keeps the combination it shows), Ambience's and Plenoptic's per-preset numbers
(fades, warps, zooms, colours, particle counts; Random has none of its own) and
Alchemy's schedule (the cycle's and each step's frames and effect counts, the
effects' chances; its one preset, Standard, is the original's). Selecting a preset
again undoes the edits. Values a picture could not survive are kept in bounds
(`cargo run --release -p wmpvis-refdiff --bin paramfuzz` sets random ones). Edited
values can be saved as presets of your own, listed after the stock ones in the
panel's menu and kept in `presets.txt` in the config folder (`~/.config/wmpvis`,
`%APPDATA%\wmpvis`, `~/Library/Application Support/wmpvis`). The web page has the
same panel (O, or the Parameters button), its presets in the browser's storage.
Nothing changes until a value is set: the original stays the default.
The one platform-specific piece is choosing the device that carries what is
playing (`crates/wmpvis-app/src/capture.rs`):

| platform | playback capture | status |
|---|---|---|
| Linux | default sink's monitor source, via PulseAudio or PipeWire's pipewire-pulse (cpal's pure-Rust `pulseaudio` backend, no libpulse) | tested on Wayland + PipeWire |
| Windows | WASAPI loopback on the default output device | untested |
| macOS | CoreAudio loopback on the default output device (macOS 14.6+) | untested |

It renders at a fixed 30 fps (`--fps`), like the web page, and turns PCM into
`TimedLevel`s with WMP9's own analysis (`wmpvis_core::live` over the bit-exact
port in `wmpvis_core::sa`): captured at 44.1 kHz when the device allows, as
16-bit PCM in one-hop buffers, newest frame first. Without new audio the state
is paused, and the frame holds, as in WMP. Keys: V next visualization, P next
preset, R next render size (Battery), E enhanced mode, U unlocked frame rate, O parameter panel,
F / F11 / double click fullscreen,
Esc leave fullscreen, Q quit. `--verbose` prints what the visualization is fed;
`--effects 0,4` limits Alchemy to some effects (here Shift + SuperStar), like the harness option.

In the Nix shell, `LD_LIBRARY_PATH` points at the Wayland/X11 libraries winit loads at runtime,
and the Vulkan loader and OpenGL/EGL that wgpu loads.

Porting rules (see `PLAN.md`): output must match the original pixel for pixel. Keep
the original's operation order and integer/float types, model `double` as `f64`
and `float` constants as `f32 as f64`, and route every `rand()` through
`wmpvis_core::Rand`. Enhancements must be opt-in and never change default output
(`docs/re/enhancements.md`).
