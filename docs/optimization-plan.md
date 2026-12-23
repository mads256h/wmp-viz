# Optimization plan: 144 fps, on the GPU where it stays exact

Goal: every visualization at 144 fps (6.9 ms a frame, presentation included) at 1440p, natively and in the
browser, **on ordinary hardware**, with original mode still pixel-perfect and enhanced mode exactly
reproducible.

## Target hardware

The development machine is among the fastest CPUs on the market, in single-core speed too, so its timings
flatter every other machine: capping threads does not make its cores slower. The targets are therefore:
- **Reference machine:** a 4-core laptop with an integrated GPU (Intel UHD 620 / Iris Xe, Apple M1, Ryzen
  APU class), a core roughly 3–4× slower than the development machine's.
- **CPU budget:** the per-frame CPU work must fit in **1.5 ms on the development machine** (≈ 5–6 ms on the
  reference), presentation included. Only original mode and enhanced mode's geometry are CPU work then; the
  full-frame passes are GPU work.
- **GPU budget:** the passes sized for an integrated GPU: a few full-frame passes at 1440p (3.7 M pixels each)
  in ≈ 3 ms.
- **Measured, not assumed,** on slower machines too:
  - GitHub Actions runners (a few server vCPUs, much slower per core): `visbench` in CI, its table in the job
    summary, plus `gpudiff` on a software Vulkan (lavapipe).
  - The web build under Chrome's CPU throttling (CDP `Emulation.setCPUThrottlingRate`, 4× and 6×) in the
    Playwright test, with the page's frame times read back.
  - Any slower machine at hand, with the app's frame-time overlay.

## Where we are

`visbench LEVELS.raw WxH...` (`crates/wmpvis-refdiff/src/bin/visbench.rs`) times `render` over 600 frames,
cycling presets. Measured on a 32-thread desktop (the native build caps at 12 threads); the browser build is
single-threaded, like the `WMPVIS_THREADS=1` column.

| | original | enhanced 1440p, 12 threads | 4 cores (p99) | 1 thread (≈ browser) | spikes (max) |
|---|---|---|---|---|---|
| Alchemy | 0.4 ms | 14.3 ms | 43 ms | 76 ms | 32 ms |
| Bars | 0.03 | 2.1 | 10 | 2.1 | 11 |
| Spikes | 0.12 | 7.7 | 19 | 7.6 | 19 |
| Particle | 0.03 | 0.6 | 0.6 | 0.6 | 0.6 |
| Plenoptic | 0.33 | 12.9 | 56 | 49 | 35 / 113 |
| Ambience | 0.18 | 37.5 | 43 | 37.2 | 155 |
| Battery | 1.05 | 32.9 | 36 | 32.7 | 196 |

Even the development machine misses 144 fps in enhanced mode by up to 8×; the reference machine would miss it
by 25× or more.

What this says:
- **Original mode is already fast enough** (≤ 1 ms). Its cost is presentation: converting and scaling the
  picture to a 1440p window on the CPU, and in the browser `putImageData`.
- **Battery's and Ambience's full-frame passes run on one thread** (`hires::Blur::run`, `hires::remap`):
  threads change nothing for them. Spikes and Bars likewise.
- **The spikes are map rebuilds**: a new movement or warp builds the original's map and upsamples it to native
  size (`hires::upsample`) inside one frame: 100–200 ms.
- **The browser has one thread**, so Alchemy and Plenoptic cost 4–5× more there.
- **So the GPU is the main path everywhere,** natively too: no CPU tuning gets 3.7 M pixels through several
  passes 144 times a second on a laptop core. The CPU work (phase 1) is the fallback, and removes the spikes.

## What 144 fps means for these visualizations

WMP called `Render` about 25–30 times a second (25 measured with Battery in a real WMP9), and most
visualizations advance one step per call: Battery, Ambience, Alchemy and Particle do whatever the rate;
Bars and Spikes step only when the audio frame changes. The analyser also makes only 30 frames a second.
Rendering the original at 144 calls a second would run them about 5× too fast, so:

- **Original mode** keeps the original's step rate (the frames stay WMP's, pixel for pixel) and *shows* at
  the display's rate: each picture stays up for several refreshes, presented with vsync and low latency.
- **Enhanced mode** can show 144 *different* frames only with motion made frame-rate independent. That is an
  enhancement per effect (per-step amounts scaled by the time step, emitters per second, analyser frames
  interpolated or made at a shorter hop; several such quirks are in `docs/re/enhancements.md`). It is its own
  track (phase 6), after the renderer can do 144.

## Exactness rules

- **Original mode stays on the CPU's exact path.** Its simulation needs x87 double behaviour and is cheap. The
  GPU only shows it: palette/RGB and the XP `StretchBlt` pixel map, all integer, so exact on any GPU.
- **Integers on the GPU are exact; floats are not portable.** WGSL's `u32`/`i32` arithmetic, shifts and
  `textureLoad` give the same bits on every backend. `f32` does not reliably: backends may fuse `a*b+c`, Metal
  compiles with fast math, transcendentals are approximate. So every full-frame pass that moves to the GPU is
  first written in **fixed-point integers**, on the CPU too. The CPU and GPU then compute the same bits, and
  the CPU stays the reference.
- **Geometry stays on the CPU** (lines, arcs, dots, particles: thousands of points, in `f64` as now). It
  becomes a list of pixel writes uploaded each frame and applied on the GPU in order, so the result is the
  same bytes.
- **Gate:** a `gpudiff` tool renders captures and enhanced runs on both paths and requires every frame to be
  byte-identical (GPU read back), on Vulkan, Metal, DX12 and WebGPU, plus a software Vulkan (lavapipe) in CI.
  Original mode also goes through `wmpvis-refdiff` against the DLL captures, as today.

## Phases

**0. Measure and pin down. ✅ Done.**
- **`visbench`** (`crates/wmpvis-refdiff/src/bin/visbench.rs`): fed `wmpvis_core::synth`, a portable
  music-like signal through WMP's analysis, so it needs no captures. Options: `--markdown`, `--vis`, `--frames`,
  `--levels`. With `--features profile` it prints each stage's time (`wmpvis_core::profile`; the spans compile
  to nothing without the feature).
- **CI job `bench`:** runs it on the GitHub runner into the job summary, with all threads and with one.
- **Browser:** `web/perf.py` runs the page in headless Chromium with Chrome's CPU throttling. It reads the page's
  `window.wmpvisPerf` (render and draw ms, worst frame); the page's stats line now shows the draw time too.
- **Desktop app:** the window title shows render and present ms (mean and worst) each second.
- **Enhanced goldens** (`crates/wmpvis-core/tests/enhanced_goldens.rs`, `enhanced-goldens.txt`): every
  visualization and preset at 960×540, 405×720 and 641×361, at least 400 frames each, hashed per 40 frames:
  270 hashes, the same with 1 thread or 12. `WMPVIS_BLESS=1` rewrites them. Pinned on x86-64 Linux (the
  platform's `sin`/`cos` round differently elsewhere).

What it showed (1440p; stage times per frame on the development machine, one thread where marked):

| | where the time goes |
|---|---|
| Battery | `remap` 17 ms + blur 12.6 ms (one thread each), present 1.6; a synchronous map build 96 ms (the 200 ms frames) |
| Ambience | `remap` 17 ms + blur 17 ms (one thread each), present 1.6; map build + upsample 53 ms (7 per 600 frames) |
| Alchemy | `shift` 10.9 ms (its blur 7.2 of it), strokes 1.6, balls 1.5, present 1.3 |
| Plenoptic | blur 6.6 ms, polylines 1.2, zoom 1.0, particles 0.8 |
| Spikes | all anti-aliased rays (7.5 ms): geometry, but long lines over many pixels; a GPU rasterising job, not a list of pixel writes |
| original mode | Battery's synchronous map build 28 ms, Ambience's 15 ms: hitches even in original mode on a slow machine |

The browser (1080p window, wasm, one thread; render + draw per frame):

| | 1× | 4× slower CPU |
|---|---|---|
| Battery enhanced | 27 ms (30 fps) | 109 ms (9 fps) |
| Ambience enhanced | 30 ms | 120 ms (8 fps) |
| Plenoptic enhanced | 30 ms | 118 ms (9 fps) |
| Alchemy enhanced | 41 ms (24 fps) | 165 ms (6 fps) |
| Spikes enhanced | 9 ms | 40 ms |
| Bars, Particle enhanced | 2–3 ms | 7–10 ms |
| original mode (Battery, 6× slower) | 2.6 ms | 11 ms, worst 21: mostly the stretch to the window on the CPU |

The canvas draw (`putImageData`) measures 0.3–1.7 ms, but compositing is not counted.

**1. CPU: parallel passes and no spikes.** These help native at once and the browser's fallback later.
- Run `Blur::run`, `remap`, Spikes' and Bars' full-frame passes, and the RGB conversion over row bands
  (`par_bands`). Each pixel is independent, so the output stays identical.
- Build movement maps ahead of time: the map a preset or movement will need, made on a worker thread as soon
  as it is chosen (or computed in parallel and cached per preset and size). No more 100–200 ms frames.
- Expected on the development machine at 1440p: Battery and Ambience from 33–37 ms to about 4–6 ms; Spikes under
  2 ms. That is the fallback's level, not the target: on the reference machine it would still be 15–25 ms.

**2. Display separated from steps, GPU presentation (wgpu, native and web).**
- Steps at the original rate on their own clock; presentation at the display's rate with vsync (FIFO or
  mailbox). Frame pacing, so a 144 Hz display shows every step for the same number of refreshes.
- Replace softbuffer (native) and `putImageData` (web) with `wgpu`: upload the frame (original mode: its own
  384×288, a few hundred KB) and scale it in the shader with the XP pixel map as an integer lookup.
- Web: WebGPU, with WebGL2 for presentation where WebGPU is missing.

**3. Fixed-point full-frame passes (CPU).** Prerequisite for exact GPU passes; also faster with SIMD on the
CPU (16-bit lanes).
- Blur (separable, integer kernel weights, one rounding at the end), bilinear remap (8-bit fractions), the
  transition blend, the fades, Alchemy's warp and blur (`fblur`), Plenoptic's full-frame passes.
- This changes enhanced output slightly, once. Side-by-side review that visual weight is unchanged, then new
  goldens.

**4. GPU compute for the full-frame passes.**
- Surfaces live on the GPU between steps. WGSL compute shaders for the phase 3 passes, one dispatch each.
- CPU geometry is recorded as pixel writes (pixel, coverage, colour, operation), sorted by pixel (stable),
  applied one thread per pixel in recorded order.
- The palette or RGB conversion and scaling end in the present pass; no per-frame readback.
- `gpudiff` must pass before a visualization uses the GPU path. Without a GPU, or if a backend fails the
  check, the CPU path runs.

**5. The browser's CPU fallback.**
- wasm threads need cross-origin isolation: GitHub Pages can't send COOP/COEP headers, but a service worker
  can add them. Then the phase 1 bands run on web workers.
- Plus the render-scale control that exists today.

**6. (Optional) Frame-rate-independent motion in enhanced mode.** For 144 distinct frames: each effect's
per-step behaviour as a function of the time step; analyser frames interpolated (or made at a shorter hop) so
the levels change smoothly. Opt-in, recorded in `docs/re/enhancements.md`; original mode untouched.

## Expected outcome (on the reference machine)

| | native 1440p | browser 1440p |
|---|---|---|
| Original mode, any | ~1–3 ms CPU + GPU present: 144 fps | same |
| Enhanced after phase 1 (CPU fallback) | ~15–25 ms: about 50 fps | unchanged (one thread) |
| Enhanced after phase 4 | ~3–5 ms CPU geometry + ~3 ms GPU: 144 fps | same, via WebGPU |

Geometry-heavy presets (Alchemy's many-point effects, Plenoptic's particle presets) are the ones to watch:
their CPU part is measured per preset in phase 0, and moves to the GPU too if it does not fit the CPU budget.

## Risks

- **wasm size:** wgpu adds to the wasm (WebGPU itself is the browser's).
- **Backend quirks:** exact integer behaviour must hold on every backend. `gpudiff` per backend, and the CPU
  fallback, cover it.
- **Pixel-write ordering:** the per-pixel ordered apply must match the CPU's sequential drawing exactly.
  Tested like the rest.
- **Phase 3 changes enhanced output:** that is a one-time visual review.
