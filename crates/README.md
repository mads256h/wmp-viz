# Rust port

| crate | what |
|---|---|
| `wmpvis-core` | the visualizations: deterministic, no platform dependencies |
| `wmpvis-web` | WebAssembly build of the core with a plain C ABI; used by `web/` |
| `wmpvis-app` | desktop app (`wmpvis`): captures the audio that is playing and shows a visualization in a window |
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

`wmpvis` uses winit (window, input), softbuffer (puts the CPU-rendered frame on
screen) and cpal (audio), so it is meant to build for Linux, macOS and Windows.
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
preset, R next render size (Battery), F / F11 / double click fullscreen,
Esc leave fullscreen, Q quit. `--verbose` prints what the visualization is fed;
`--effects 0,4` limits Alchemy to some effects (here Shift + SuperStar), like the harness option.

In the Nix shell, `LD_LIBRARY_PATH` points at the Wayland/X11 libraries winit loads at runtime.

Porting rules (see `PLAN.md`): output must match the original pixel for pixel. Keep
the original's operation order and integer/float types, model `double` as `f64`
and `float` constants as `f32 as f64`, and route every `rand()` through
`wmpvis_core::Rand`. Enhancements must be opt-in and never change default output
(`docs/re/enhancements.md`).
