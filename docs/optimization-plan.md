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
- **The browser has one thread**, so Alchemy and Plenoptic cost 4–5× more there (until phase 5).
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

**1. CPU: parallel passes and no spikes. ✅ Done.** Every change keeps the output: the enhanced goldens are
unchanged with 1, 3, 7 and 12 threads, and all 182 captures still match the DLLs.
- `hires::Blur::run` and `remap` (Battery, Ambience) on row bands; the indexed present (`present_indexed`,
  a 256-entry table) on row bands.
- Map builds on threads: each entry is pure, so the deterministic part runs on threads and only the
  `rand()` part stays in order. Battery: `finish_rows` computes the original's base positions in parallel,
  then jitters and stores in the original order; enhanced rows draw Swirl's jitter values first, then
  compute the rows in parallel, and the synchronous build does all remaining rows in one call (the same
  `rand()` calls). Ambience: `Geom::polar` by rows, `hires::upsample` by rows.
- Shapes on threads: `raster::draw_par` replays recorded shapes (`raster::Op`) on each band, clipped to its
  rows (`Canvas::rows`, `segment_pixels`' row range) without moving the coordinates, so each pixel gets the
  same shapes in the same order and the same coverage (a test compares it with drawing in order). Spikes
  draws its rays this way. Alchemy's and Plenoptic's banded lines now clip the same way; they used to shift
  the coordinates by the band's first row, which is not exact in `f64` and so could have depended on the
  number of threads.
- `visbench --preset N` times one preset.

Results, enhanced at 1440p (mean, worst in brackets), on the development machine:

| | before | all threads | 4 cores |
|---|---|---|---|
| Battery | 33 ms (196) | 5.0 ms (28) | 9.7 ms (65) |
| Ambience | 38 ms (155) | 6.2 ms (16) | 11.6 ms (39) |
| Spikes | 7.7 ms (19) | 2.5 ms (4.8) | 3.7 ms (6.5) |
| Alchemy | 14 ms (32) | 15 ms (36), unchanged | 24 ms (47) |
| Plenoptic | 13 ms (35) | 11.6 ms (24) | 14.7 ms (34) |
| Bars, Particle | 2.1, 0.6 ms | the same | the same |

Map builds: Battery's synchronous enhanced build 96 → 11.5 ms; original mode Battery 28 → 3.2 ms, Ambience
15.5 → 1.5 ms (no more original-mode hitches); Ambience's enhanced build + upsample 53 + 32 → 6 + 3.5 ms.

Left for the next phases: Alchemy's and Plenoptic's blur (`fblur`, four `f32` per pixel: memory-bound at
1440p, 7 ms), Battery's synchronous enhanced build on few cores (still a 65 ms frame on 4), Bars' full-frame
fill and copy (1–2 ms). The browser is unchanged (one thread).

**2. GPU presentation, apart from the steps. ✅ Done.** The frame goes up as it is and is laid out in a shader;
the pixels are the CPU reference's, checked by reading them back.
- `wmpvis_core::present`: the layout (`Layout`: the frame's crop, where it goes in the window, letterboxed as
  the original did) and XP's `StretchBlt` (COLORONCOLOR) pick, `source(i, s, d)`, as integer arithmetic; `blit`
  is the CPU reference. The app's softbuffer path and the page's 2D-canvas fallback use it.
- `wmpvis-gpu` (wgpu 31): `Presenter` uploads the frame's bytes (B G R X) to an `Rgba8Unorm` texture through a
  reused staging belt and draws one triangle; the fragment shader picks the source texel with `textureLoad` by
  the same integer rule and swizzles (`present.wgsl`). The target is a format (or view) without sRGB encoding,
  so bytes pass unchanged. `tests/exact.rs` renders frames of 384×288 to 2560×1440 into windows that are one
  pixel off, much larger, much smaller, and zoomed, reads the target back and compares it with `blit`: identical
  on an RTX 4070 (Vulkan), the Ryzen's integrated RADV and lavapipe. CI installs lavapipe and sets
  `WMPVIS_REQUIRE_GPU`, so there it must run rather than skip.
- The app (`gpu.rs`): the fast adapter by default (an integrated GPU that does not drive the display can leave
  the window black: seen with RADV under Wayland next to an NVIDIA card); mailbox presentation where offered,
  vsync otherwise, frame latency 1; the frame uploaded only when a new step has been rendered, the window
  redrawn on a new step or a resize. softbuffer remains as the fallback (no adapter, or `--cpu-present`).
- The page (`web/present.js`): WebGL2, the canvas at the stage's size in device pixels, the same rule in GLSL
  (`texelFetch`, unsigned integers, rows flipped); enhanced frames rendered smaller are scaled smoothly there
  instead of by CSS. The wasm module now hands out the frame's own pixels (`wmpvis_pixels_ptr`) and the layout
  (`wmpvis_layout`); `wmpvis_shown_rgba` is the CPU reference and the fallback without WebGL2.
  `web/perf.py --check` compares the canvas with it for every visualization, original and enhanced, at odd
  sizes including the one-pixel stretches: identical in headless Chromium (CI runs it too).
- Steps keep their own clock (`--fps`, 30 by default; the page 30) and presentation follows them, so a fast
  display shows each step until the next. Exact pacing (each step for the same number of refreshes) is not
  done: 30 steps on 144 Hz is 4.8 refreshes each, as on any display that is not a multiple of the rate; WMP had
  the same.

Results:
- Browser, original Battery with the CPU 6× slower: 11 ms a frame (worst 21) → 3.9 ms (worst 11), all of it
  rendering; drawing is 0.1–0.2 ms. Enhanced at 1080p the draw is 0.3 ms (1.5 at 4× slower); rendering (one
  thread) is unchanged, which is phases 3–5.
- Desktop app, 930×1025 window: present 0.3–0.4 ms in original mode. In enhanced mode the frame is the window's
  size, and uploading it (3.8 MB) to the RTX 4070 takes 0.2–1.4 ms against 60 µs for a memcpy in memory and
  0.15 ms to the integrated GPU: the mapped memory sits behind a PCIe link that the driver slows down while the
  GPU is nearly idle. Phase 4 removes this upload (surfaces stay on the GPU).

**3. Fixed-point full-frame passes (CPU). ✅ Done.** Every full-frame pass of enhanced mode is integer
arithmetic on integer tables, so a GPU can repeat it exactly; the tables (maps, kernels, zoom rows and
columns) are made on the CPU, in floating point, as before. Shapes are still drawn in floating point onto the
fixed-point pictures (phase 4 records them as pixel writes).
- Positions are in 1/256 pixel (`hires::Pos`, `fix`). Bilinear sampling uses 8-bit weights and one rounding,
  and every product fits 32 bits (`hires::bilerp`). Battery's transition mixes the old and new maps with `t` in
  1/65536, in two halves so 32 bits suffice (`hires::mix`).
- Battery and Ambience (8-bit indexed): the blur's kernel is quantised to 1/4096 per axis, symmetric and summing
  to exactly 4096 (`kernel_fixed`). The across sums stay unrounded (1/4096), the down sums are in 1/2²⁴ plus
  the original's 0.1 bias, and the index is taken by a shift.
- Alchemy and Plenoptic (colour): each channel is a `u16` in 1/256 of a level (`fblur::Px`), half the memory of
  four `f32`. In the blur (`fblur`), each axis keeps unnormalised sums through its stages (box sums, kernel sums)
  and divides once at the end, rounding to the nearest, by exact division (a multiply by a 32-bit reciprocal
  with a proven bound; a GPU's `/` gives the same result). A flat field stays exactly flat, which Alchemy's
  rounding down to whole levels relies on. A stage divides early only if the sums could reach 2³¹ (past about
  4K). The box's running sum is two passes, the per-pixel change and then the sum, because in one pass LLVM
  reassociates the integer sum into a two-operation dependency chain. Alchemy's shift builds its native map
  when the table changes (38 times in 600 frames) instead of every frame. Plenoptic's zoom samples through
  per-row and per-column tables, and its frame darkens by 8-bit weights.
- `snaps` (refdiff) saves enhanced frames of every visualization and preset for comparison by eye.

The output changed once, by rounding only. Over 112 frames of every preset at 960×540, the largest mean
difference is 0.31 of a level (Battery preset 14), no pixel moves by more than 24, and mean brightness is the
same to 0.1. Side by side the frames look identical. Bars, Spikes and Particle are untouched. The new goldens
(180 of 270 lines changed) are the same with 1, 3, 7 and 12 threads, and all 182 captures still match the DLLs.

Results, enhanced at 1440p (mean ms), natively:

| | before | after, all threads | before, 4 threads | after, 4 threads |
|---|---|---|---|---|
| Alchemy | 14.5 | 10.3 | 27.3 | 20.1 |
| Plenoptic | 11.3 | 8.5 | 17.0 | 16.7 |
| Ambience | 6.2 | 6.0 | 12.2 | 11.9 |
| Battery | 4.9 | 4.6 | 10.1 | 9.2 |

In the browser (1080p, wasm with SIMD, one thread): Battery 27 → 13 ms and Ambience 30 → 15 ms (both now 30 fps
at 1×). Alchemy 41 → 45 ms and Plenoptic 30 → 35 ms are slower: wasm has no packed 32 × 32 → 64-bit multiply
for the division, and an `f64` division was worse still (65 ms). Not done: SSE2, the native baseline, has no
packed 32-bit multiply, so the integer bilinear and kernel passes run partly scalar. A `target-cpu` build or
runtime dispatch would vectorise them, but phase 4 moves them to the GPU anyway.

**4. GPU compute for the full-frame passes.** ✅ All four (Battery, Ambience, Plenoptic, Alchemy), natively
and in the browser (WebGPU).
- Surfaces live on the GPU between steps. WGSL compute shaders for the phase 3 passes, one dispatch each.
- CPU geometry is recorded as pixel writes (pixel, coverage, colour, operation), sorted by pixel (stable),
  applied one thread per pixel in recorded order.
- The palette or RGB conversion and scaling end in the present pass; no per-frame readback.
- `gpudiff` must pass before a visualization uses the GPU path. Without a GPU, or if a backend fails the
  check, the CPU path runs.

How it is built:
- `wmpvis_core::record`: in recording mode (`Visualization::set_recording`) an enhanced render does not
  touch its picture. It records a `Script` instead: passes (reset, fill, pixel writes, remap, blur, the edge
  strips' table) and how to present (Ambience's pictures are bottom-up: flipped). Shapes (lines, discs,
  rectangles, single pixels) are kept until a pass needs them. Then they are drawn on threads by bands of
  rows, each covered pixel a write (pixel, colour, coverage in 1/65536), and each band sorts its writes by
  pixel, keeping their order (counting sorts by column, then row), so the bands join in order. Drawing
  per band gives each pixel the same shapes in the same order (`tests::recorded_shapes_replay_as_drawn`).
  There are four bands a thread, taken in turn: drawings often fill some rows and leave others (Smokey
  Circles' rings: 8.3 → 5.7 ms at 4 threads). The band buffers are kept from frame to frame; fresh ones
  cost more in page faults than the sort.
- Colour pictures (Plenoptic's: four 16-bit channels) have their own passes: reset, blur (`wmp::fblur`'s
  stages, each recorded with its divisor), sampling between pixels (the zoom), writes, cones, bars. Their
  drawing is painters: closures that, given a band of rows, give its writes (add, blend, scale). The CPU
  runs the same painters and applies their writes at once (`record::paint_now`), so both paths draw from
  one piece of code. The lines' blend is integer now (`record::blend16`). Saturating additions give the
  same in any order, so each band sums them per pixel and writes each pixel once. Particles and Vox's bars
  were the most writes (2 and 0.45 million a frame at 1440p). They are passes of their own now, in
  integers on both paths: cone positions in 1/64 of a logical pixel, brightness from a table by distance
  squared, added with atomics on the GPU; each bar's ends and its colour ramp in 1/256. Fountain went
  from 35 to 1 ms a frame (one thread). Enhanced Plenoptic changed by rounding (goldens re-blessed, only
  Plenoptic's).
- Alchemy: the shift is a colour remap through its map (shared like Battery's, uploaded when the table
  changes) and the wrapped blur rounded down to levels; strokes and balls are painters. A ball's
  `color + (p − color)·k` passes 1 when the level does, so blends take a signed weight and clamp
  (the same as before for weights from 0 to 1). Enhanced Alchemy changed by rounding (goldens re-blessed,
  only Alchemy's).
  Maps and kernels are shared (`Arc`), so the GPU keeps one as long as the visualization does and uploads
  it once.
- Shape blending on 8-bit pictures is integer arithmetic now (`raster::blend8`, coverage in 1/65536) on the
  CPU too, so the GPU repeats it. That changed enhanced Battery and Ambience once more, by rounding only:
  at most 0.07% of a frame's pixels, nearly all by 6 levels or less. The goldens were re-blessed (only those
  two).
- `wmpvis_core::plan` turns scripts into what a GPU runs, for any API: buffers to make, maps to upload,
  compute dispatches (a pipeline, its bindings, its grid). `wmpvis_gpu::Indexed` replays plans with wgpu, the
  page with WebGPU (below), so what runs is decided, and tested, in one place. Pictures are one `u32` a
  pixel. The passes are `plan/*.wgsl`. The
  blur works on tiles in workgroup memory, pairs the symmetric kernel's taps, and has no integer remainder:
  on the Ryzen's 2-CU iGPU a 1440p blur went from 60 to 7 ms. Writes are applied one invocation per pixel,
  in order. A fill is the table pass with one value. The palette pass writes the frame's pixels, and a
  buffer-to-texture copy gives them to phase 2's presenter. Colour pictures are two words a pixel
  (`plan/rgb/*.wgsl`). Each blur stage is a dispatch (sums between stages: 16 bytes a pixel, so 4K fits
  a 128 MiB binding; larger pictures than the device holds make the app draw that one on the CPU).
- `wmpvis_gpu::check` / `gpudiff`: two copies of a visualization, one on each path, compared frame by
  frame. `tests/passes.rs` covers every preset at an odd size, playing, paused and stopped (the fade and
  the fill); CI runs it on lavapipe. `colour_blurs_match_the_cpu` takes the colour blur where no preset
  does (stages dividing early, wrapping more than once, rounding down to levels; it found the CPU's
  wrapped blur failing when it reaches past the whole picture, fixed). `colour_remap_matches_the_cpu`
  and `colour_writes_match_the_cpu` compare raw 16-bit pictures, where frames cannot show it: the
  remap's rounding (Alchemy's blur rounds down after it) and blends past either end (balls above level
  1, which the synthetic signal never reaches). The app runs `check::selftest` (11 runs, 200×150,
  about 0.5 s) on its adapter before recording, and keeps the CPU path if it fails. Identical on the
  RTX 4070, RADV (Raphael iGPU) and lavapipe: Battery's 26 presets, Ambience's 14 and Plenoptic's 7,
  300 frames at 643×361 and 200 at 1921×1081 (Plenoptic also at 4K and 1100×2400); Alchemy 4000
  frames at 1921×1081 (12,790 strokes, 2,832 balls, a shift every frame and 89 new maps in 2000), 1500
  at 4K, 3000 at 700×1500. A one-unit change in any pass is caught, by frames or the raw tests.

- The page (`web/gpu.js`): with WebGPU, the wasm module plans (`wmpvis_gpu_start`, then after each render
  `wmpvis_gpu_plan`: the commands as words, with addresses into its memory for the data, writes and maps) and
  the page replays the plan; the shaders come from the module (`wmpvis_shader`), the same text as natively.
  WebGPU then also presents (`plan/present.wgsl`, the native shader), the GPU's frame copied to a texture
  without leaving the GPU. The page starts at once, on the CPU, and runs the native self-test's cases on the
  synthetic signal (`wmpvis_render_synth`), CPU against GPU, beside it (0.85 s on the RTX 4070); only if all
  are identical do the passes move to the GPU, and an enhanced visualization starts again recording. Without
  WebGPU (or `?gpu=0`) WebGL2 presents and the passes stay on the CPU. Chrome's WGSL compiler (Tint) wants
  parentheses that naga does not (`a | b << 16`).
- `web/perf.py --gpu-check` compares every preset of the four, the page's GPU against its CPU, 300 frames at
  321×241 and 97×61: identical in Chromium on SwiftShader (its Vulkan on the CPU, also in CI with fewer
  frames) and on the RTX 4070 (`--vulkan`, inside `nix develop`). `--check` covers the WebGPU presenter as it
  did WebGL2's (both identical). Headless Chromium needs the full browser in new headless mode with
  `--enable-gpu` for a WebGPU canvas: in Playwright's headless shell the device is destroyed at once.

Results at 1440p (`gpubench`, `visbench`; ms per frame, mean / p99; the GPU path on the RTX 4070, its
CPU part and the whole frame waited for):

| | CPU path | GPU path: CPU part | GPU path: whole frame |
|---|---|---|---|
| Battery, 1 thread | 27.7 / 32.4 | 3.4 / 14.3 | 4.4 / 15.2 |
| Battery, 4 threads | 9.1 / 15.9 | 2.1 / 9.4 | 3.0 / 10.3 |
| Battery, 12 threads | 4.6 / 12.2 | 1.7 / 5.2 | 2.5 / 6.0 |
| Ambience, 1 thread | 34.9 / 41.5 | 5.2 / 18.8 | 6.2 / 19.9 |
| Ambience, 4 threads | 11.7 / 18.3 | 3.4 / 11.4 | 4.3 / 12.5 |
| Ambience, 12 threads | 6.0 / 12.2 | 2.7 / 8.0 | 3.6 / 9.1 |
| Plenoptic, 1 thread | 44.1 / 80.8 | 4.9 / 45.2 | 7.5 / 47.6 |
| Plenoptic, 4 threads | 16.2 / 34.3 | 2.4 / 17.5 | 4.9 / 19.8 |
| Plenoptic, 12 threads | 8.6 / 19.6 | 1.7 / 11.8 | 4.2 / 14.3 |
| Alchemy, 1 thread | 63.6 / 87.8 | 7.7 / 28.9 | 10.9 / 32.1 |
| Alchemy, 4 threads | 20.9 / 35.0 | 3.3 / 13.2 | 5.3 / 15.5 |
| Alchemy, 12 threads | 10.6 / 17.7 | 1.9 / 8.9 | 3.8 / 11.1 |

Plenoptic per preset, GPU path's CPU part, one thread / 12: Smokey Circles 11.5 / 4.0, Smokey Lines (in
Random) 10.0 / 2.7, Vox, Flame, Fountain, Spyro about 1 / 0.6. The CPU path's Plenoptic row is the mean of
its four main presets (Circles, Vox, Fountain, Spyro; visbench per preset) and their worst p99.

The GPU's own work is under 1 ms (Plenoptic and Alchemy about 2–3 ms) on the RTX 4070 and about 10 ms (Battery) to
15 ms (Ambience) on the Ryzen's display-only 2-CU iGPU. What stays on the CPU: drawing the shapes (Battery
about 125k pixel writes a frame on average, Ambience 350k; Swirl's spokes and Battery's busiest presets up
to 1.5 million), Plenoptic's anti-aliased waveform lines (up to 1.3 million writes when loud), Alchemy's
strokes and balls (140k a frame on average, up to 1.2 million) and the maps, built when a movement (or
Alchemy's shift table) changes. Those are the p99s.

The page at 1080p (1920×1048 stage) in headless Chromium on the RTX 4070 with Chrome's CPU throttling
(`web/perf.py --vulkan`; render ms: the wasm's part, now recording and planning; the GPU's replay is in draw):

| | CPU slow-down | passes on the CPU: fps, render ms | passes on WebGPU: fps, render + draw ms (worst) |
|---|---|---|---|
| Battery | 1× / 4× / 6× | 30, 12.3 / 17, 48.1 / 11, 73.5 | 30, 1.0 + 0.2 / 30, 2.7 + 0.9 / 30, 4.9 + 1.1 (22) |
| Ambience | 1× / 4× / 6× | 30, 14.8 / 15, 56.5 / 10, 88.1 | 30, 1.2 + 0.3 / 30, 3.1 + 0.8 / 30, 4.8 + 1.5 (8) |
| Plenoptic | 1× / 4× / 6× | 23, 35.2 / 7, 139.5 / 5, 210.7 | 30, 2.9 + 0.5 / 31, 10.4 + 2.0 / 30, 15.1 + 2.8 (27) |
| Alchemy | 1× / 4× / 6× | 19, 45.9 / 6, 185.2 / 4, 282.0 | 30, 1.0 + 0.2 / 30, 2.7 + 0.6 / 30, 3.7 + 0.8 (25) |

The worst frames are map builds and loud drawing, as natively. The wasm grew from 556 to 613 KB (planner,
shaders, the synthetic signal for the self-test); wgpu is not in it.

**5. The browser's CPU fallback.** ✅ Done: the page spreads the CPU's work over threads like the native
build, wherever it may share memory with workers.
- **Two builds.** `web/build.sh` makes `pkg/wmpvis.wasm` (one thread, as before) and `pkg/wmpvis-mt.wasm`:
  the same crate for `wasm32-wasip1-threads`, stable Rust's wasm target with threads (the flake's toolchain
  comes from rust-overlay, since nixpkgs' rustc lacks its std; `--cfg wmpvis_threads`, set in
  `.cargo/config.toml`, turns the pool on). `web/wasm.js` loads the threaded one when the page is
  cross-origin isolated, else the other; `threads=N` in the URL sets the count (default: the browser's
  `hardwareConcurrency`, up to 12), `threads=1` forces the single-threaded build.
- **Isolation.** GitHub Pages cannot send COOP/COEP, so a service worker (`web/sw.js`) adds them to every
  response; the page registers it and reloads once, the first time.
- **Threads.** The threaded build is a WASI module: `web/wasm.js` gives it the few WASI functions it
  imports and `wasi.thread-spawn`, which starts a web worker (`web/thread.js`) on the same shared memory.
  `wmpvis_core::par` is now where all threading lives: natively `std::thread::scope` as before; in the
  threaded wasm, helpers started once that park until a job is published (a ticket of generation, count
  and next index, claimed by compare-and-swap). The browser's main thread may not block (a wait traps
  there), so it takes part in each job and then spins until the helpers are done, and nothing in the
  threaded work takes a sleeping lock: `on_threads`' queue became an atomic index, the paint scratch pools
  `par::Spin`, and the threaded build's allocator spins around the C runtime's `malloc`. A helper that
  traps says so in the shared memory, so the main thread panics instead of spinning forever.
- **Exactness.** The results never depended on the number of threads (the goldens with 1, 3, 7 and 12),
  and native output is unchanged (goldens, all 182 captures). `web/perf.py --threads-check` renders every
  preset of every visualization, enhanced, at odd sizes and with smooth steps, with 1, 3 and the default
  number of threads: identical. The page checks (`--check`, `--gpu-check`) now run on the threaded build.
  CI runs all of them.

The page at 1080p (1920×1048 stage), CPU passes (`gpu=0`), unthrottled, on the 32-thread desktop
(`web/perf.py --gpu 0 --threads N`; render ms a frame):

| | 1 thread | 4 threads | 12 threads |
|---|---|---|---|
| Battery | 14.7 | 6.7 | 5.9 |
| Ambience | 15.0 | 4.7 | 3.4 |
| Plenoptic | 38.0 (26 fps) | 11.6 | 7.4 |
| Alchemy | 47.7 (21 fps) | 13.1 | 7.0 |

All of them now hold 30 fps from 4 threads. The WebGPU path's CPU part (recording, drawing shapes)
gains too: with Chrome's CPU throttled 6×, Plenoptic 14.2 → 4.4 ms and Alchemy 1.9 → 1.2 ms a frame (12
threads; its worst frames 27.5 → 14.0 and 20.3 → 4.6 ms). Chrome's throttling may not slow workers as it
does the main thread, so throttled threaded numbers flatter; the unthrottled table is the fair comparison.
The threaded module is 819 KB against 716 KB; a page loads one of them. The render-scale control (Auto)
stays for machines that are still too slow.

**6. Frame-rate-independent motion in enhanced mode.** ✅ Done: the *unlocked* switch (app `--unlocked`, key
U; page checkbox, `unlocked=1`), separate from enhanced and only in effect with it, renders at the display's
refresh rate instead of 30 fps, each render a step of `30 / rate` of a frame, and nothing moves faster. How
each visualization does it, and the analyser's fresh windows, are in `docs/re/enhancements.md` ("Unlocked
frame rate"). `wmpvis_core::pace` keeps the time (`Pace` in the visualizations, `Pacer` in the hosts: the
shown rate measured, 0–3 renders per shown frame, stalls dropped). Checks:
- `speedcheck` (`crates/wmpvis-refdiff`) runs every preset at 30 fps and at `--hz` and compares motion per
  30th of a second and brightness (all within 25%), and how far apart the runs' frames are: 0 for the
  feedback visualizations, whose frames are the 30 fps ones exactly.
- `gpudiff --hz N` and the GPU self-test compare the GPU's smooth renders with the CPU's (identical).
- Step 1 (locked) is untouched: the goldens, the captures and `gpudiff` at 30 Hz are unchanged.

## Expected outcome (on the reference machine)

| | native 1440p | browser 1440p |
|---|---|---|
| Original mode, any | ~1–3 ms CPU + GPU present: 144 fps | same |
| Enhanced after phase 1 (CPU fallback) | ~15–25 ms: about 50 fps | the same after phase 5 (threads) |
| Enhanced after phase 4 | ~3–5 ms CPU geometry + ~3 ms GPU: 144 fps | same, via WebGPU |

Geometry-heavy presets (Alchemy's many-point effects, Plenoptic's particle presets) are the ones to watch:
their CPU part is measured per preset in phase 0, and moves to the GPU too if it does not fit the CPU budget.

## Risks

- **wasm size:** wgpu would add to the wasm; the page replays plans itself instead (+57 KB in all).
- **Backend quirks:** exact integer behaviour must hold on every backend. `gpudiff` per backend, and the CPU
  fallback, cover it.
- **Pixel-write ordering:** the per-pixel ordered apply must match the CPU's sequential drawing exactly.
  Tested like the rest.
- **Phase 3 changes enhanced output:** that is a one-time visual review.
