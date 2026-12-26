# Dormant features and bugs: candidates for an "enhanced" / fixed mode

Things present in the original binaries that the shipped configuration never uses, and bugs and quirks the
faithful port reproduces on purpose. The port matches the shipped behaviour exactly. Everything here is an
opt-in idea for later, and none of it may change default output.

## Enhanced mode

`Visualization::set_enhanced(true)` (app: `--enhanced`, key E; `wmpvis-refdiff CAPTURE --enhanced WxH --shots
F,.. --out DIR` renders a capture that way for inspection). Off, every visualization stays pixel-exact; the
regression captures are re-run after each change.

- **High resolution, original proportions.** A visualization draws at the window's size in physical pixels,
  scaled by `k = min(W / refW, H / refH)` against the size it was designed at. Everything measured in pixels
  is multiplied by `k`, so things take the same share of the screen and the same visual weight as in the
  original. Shapes are drawn as shapes, not enlarged pixels: positions at full precision and anti-aliased
  edges (`wmpvis_core::raster`: fractional rectangles, lines with round ends, round dots, and a coverage mask
  for polylines). The extra space on the window's longer side is used the way the original used a window of
  that shape: no stretching, no letterboxing.
- **Fixes** for the clear bugs listed below, per visualization. Dormant features and changes of character
  are not part of it.
- **Audio:** the host passes spectrum A (fixed 21.5 Hz bins, see "Spectrum choice inverted").

| visualization | reference | status |
|---|---|---|
| Bars and Waves | 384×288 | ✅ layout from the reference-scale window with exact, anti-aliased bar edges; fall speeds, jitter, trail step and peak thickness scaled; scope as one smooth line through all 1024 samples, dots round; first frame not skipped |
| Spikes | 384×288 | ✅ smooth rays and round dots `k` wide at full precision; rays offset half a step; colour floored at 0; decay stops at the floor; repeated frames floored |
| Particle | 384×288 | ✅ round points `k` wide at their exact projected positions; centred vertically too; no present-rectangle cropping; repeated time stamps add no row |
| Battery | the `Resolution` setting's size (384×288 by default) | ✅ see below |
| Ambience | `Assault_Resolution`'s size (256×192 by default) | ✅ see below |
| Plenoptic | 256×192 (the default `Plenoptic_Resolution`) | ✅ see below |
| Alchemy | 384×288 (the DirectDraw size) | ✅ see below |

### Unlocked frame rate (smooth motion)

`Visualization::set_step(step)` (app: `--unlocked`, key U; page: the *Unlocked fps* box, `unlocked=1`): a
switch of its own, in effect only in enhanced mode. The host renders at the display's refresh rate and each
render advances `step = 30 / rate` of an original frame (`wmpvis_core::pace`), so everything keeps the
original's speed. The audio: `LiveAnalyzer::set_fresh` analyses the newest 2048 samples at each render, as the
DMO's frames would be at that moment, its in-place windowing quirk included (carried-over samples windowed
twice), so the levels change smoothly instead of 30 times a second. Paused when no audio arrives for 0.5 s
(renders no longer skip repeated time stamps).

- **Bars and Waves:** fall and peak speeds times the step; the trail shifts a step's share of its pixel each
  render; jitter and the trail's slots once a frame.
- **Spikes:** decay times the step; the rays rise only on whole frames (finer sampling finds higher peaks).
- **Particle:** rows born once a frame, a frame's fraction along; motion, fall and turning times the step.
- **Plenoptic:** the blur a step's share of its variance and loss, the zoom `zoom^step`, the waveforms' paint
  a step's share (the shapes from the frame's audio, taken once a frame); Vox's bars set once a frame; the
  particles simulated on whole frames and drawn between their last two positions.
- **Alchemy, Ambience, Battery:** the original's frames run once a frame of time, exactly (their pictures at
  whole frames are the 30 fps ones); the renders between show the latest picture *flowed on*: each pixel the
  step's share of the way along the frame's displacement map (Alchemy's shift table, the warp, the movement
  with its transition), resampled once and never fed back, so nothing compounds (`wmp::hires::Flow`;
  wrap-arounds the short way, jumps past 32 logical pixels such as mirrors whole). Stepping the feedback itself
  was tried for Alchemy: the sub-pixel resampling compounds into about three times the blur, and the
  rounding down then dims the picture.

### Battery

Battery is a feedback picture: each frame the previous one is moved through the movement's map, effects are
drawn on it, and a blur fades it. Enhanced, the picture is at the window's native size and everything else stays
in *logical* pixels (`wmp/hires.rs`, shared with Ambience; `battery/hi.rs`): a surface of the window's shape that
is as large as the chosen resolution at that shape (both sides even, as every original size is: the formulas
centre on `w − cx`), `k` native pixels to a logical one.

- **Movements:** each native pixel's source comes from the class's formula at that pixel's logical position, at
  full precision, and is sampled between pixels. The original truncates every source position towards zero,
  which moves everything half a pixel a frame outward from the centre (half of what makes the centred movements
  stream); its average, `sign(v)·max(|v| − ½, 0)`, is kept. Counts it truncates (rings, tiles, lobes, sectors)
  stay truncated. Swirl's jitter has the original's mean and variance.
- **Two sizes:** what the original measures against its surface as a *scale* (a pull's strength, a wave's
  period, a ring's width, an orbit, a ray's length, the camera of CDotPlane, Randomization's movement timer)
  uses the reference size; the centre and the edges are the logical surface's. A wide window then shows the
  original's picture with more of it at the sides, rather than one with weaker movements.
- **Blur:** a Gaussian with the variance of the original's 5-pixel cross scaled by `k` (0.4·k² per axis), so it
  spreads as far per frame; rounded down as `sum / 5` is on average, then through the fade ring.
- **Effects:** lines `k` wide and round dots of a logical pixel's area, anti-aliased in palette indices (the
  palettes are gradients); CWaveEdge between samples; CEdgeTrace's marks whole logical pixels. Positions at full
  precision.
- **Same choices:** enhanced mode makes the original's `rand()` calls at the same moments (Swirl's per pixel of
  the reference surface, from the shared generator; its jitter values from its own), and builds a queued map over
  as many frames. Randomization therefore picks the original's movements, effects and palettes for the same seed,
  whatever the window's shape (test `enhanced_keeps_the_rand_stream`).
- **Fixed:** the palette lock survives the surfaces being made (so a locked stock preset keeps its palette);
  `CJDar`'s and `CGalaxy`'s arcs give a vertical offset its real angle.
- The surfaces are made again (cleared) when the window's size changes. About 17 ms a frame at 1920×1080; a stock
  preset's map is built when it is chosen (~50–80 ms once).

### Ambience

The same scheme as Battery (`ambience/hi.rs`), with one difference in the maps:

- **Maps:** the original's integer map is built on the logical surface, and each native pixel moves by the
  displacement of the logical pixels round it, interpolated between their centres (`hires::upsample`), except
  across seams (neighbours more than 1.5 pixels apart: a lens's edge, the identity's border). Ambience's look
  depends on its truncations' coherent part (whole sectors moving a pixel more): it is what draws Warp's spiral
  arms, Bubble's spokes and Water's streaks, which full-precision maps lose. Their pixel-to-pixel noise averages
  out. (Battery keeps full-precision maps: CSwirlShift's per-pixel jitter would read as seams everywhere.)
- **Two sizes:** amplitudes, radii, scope offsets from the centre, the map builders' scales (pulls, the lens, the
  twist, Thingus's rings), Niagara's drip size and Drain's fans from the reference size (`Geom::sw`, `sh`); the
  centre, the edges, the scopes' span and the fans of Windmill, X Marks the Spot and Thingus (a window wide) from
  the logical surface.
- **Shapes:** scopes, circles, curves and drips as smooth lines `k` wide through the samples at full precision;
  dots round; sparks, edge pixels and Drain's grid whole logical pixels. The blur repeats the edges (the original
  leaves its border unblurred).
- **Same choices:** the original's `rand()` calls (sparks counted on the reference area, Niagara's random edge
  pixels drawn on the reference size and spread over the surface), so Random picks the original's presets
  (test `enhanced_keeps_the_rand_stream`). About 18 ms a frame at 1920×1080.

### Plenoptic

A 32-bit canvas instead of palette indices (`plenoptic/hi.rs`), kept in floating point at native size, rows
bottom-up like the original's DIB:

- **Blur:** the 4-neighbour average scaled by `k`, a Gaussian with the same variance per axis: 0.5 per pass
  when it copies into a Smokey layer's canvas, 1.0 in place (each pixel reads its already blurred neighbours
  below and to the left, which doubles the spread; it adds no drift). The loss per pass is the fade plus what
  rounding the sum down loses on average: `fade + 0.375` copying, `2·fade + 0.75` in place (the in-place
  fade compounds the same way; both measured on the original's integer code). Narrow blurs use a sampled kernel,
  wide ones three box passes of nearly the same variance.
- **Smokey:** the zoom samples between pixels about the same centre; the waveforms are anti-aliased lines `k`
  wide, each pixel taken once by its largest coverage and combined as the original's repeated plots do (Average
  90% of the way to the colour; Add twice the colour, saturating).
- **Vox:** a bar per native column, bins spread over the surface's width; the original's every-second-row
  plotting as half strength.
- **Flame, Fountain, Spyro:** the simulation is unchanged; each sprite is a cone drawn at its exact position
  at native resolution.
- **Two sizes:** the rings, waveform amplitudes, bar heights, sprites and the particles' projection from the
  reference size, placed at the centre; the waveform lines, the spectrum and the black frame span the surface.
  The random choices do not depend on the size.
- About 4–9 ms a frame at 1920×1080: the blur, zoom, drawing and conversion run in bands of rows on up to 12
  threads (one on wasm).

### Alchemy

The effects run as in the original, on the 384×288 reference geometry, so they make the same `rand()` calls
and the schedule picks the same effects, parameters and colours (test `enhanced_keeps_the_rand_stream`, wide
and tall). Only their drawing changes, onto a floating-point picture at native size (`alchemy/hi.rs`):

- **Shift:** its tables are built for the logical surface (the window's shape), at the reference's pace (three
  reference rows a frame, a taller table in step, so it completes at the same frame and Randomize waits as
  long). Each native pixel moves by the logical pixels' displacement, interpolated except across seams, as in
  Ambience. The MMX path's character stays: the shifted image lands two rows down (the picture streams
  downwards) and the top two rows are filled from the table's first two pixels. The blur is a Gaussian of
  `(3·avg4 + c) / 4`'s variance (0.375 per axis) that **wraps round the edges** like the MMX code (the top
  row's upper neighbour is the bottom row) and is **rounded down to whole levels** like its integer sums. Both
  matter: with black edges or a fixed average loss, the dim flat backgrounds the original keeps for minutes
  fade to black.
- **Lines** (WonderWave, SuperStar, AtomBalls' wave) are the same points unrounded, as anti-aliased strokes
  with the cross-section each `CTLineRender` mode leaves (measured on the original's plotter, test
  `line_profiles`: mode 0 a 10% line, mode 1 a solid core with 55% shoulders, modes 2–3 softer, by the blend),
  inside the modes' margins.
- **Balls:** AtomBalls' disc and rim at full precision.
- **Two sizes:** SuperStar centred at the reference scale; WonderWave through the centre and as long as the
  surface's diagonal (the same points, spaced out); AtomBalls' positions spread over the surface (they wander
  the whole window), their sizes the reference's. BassBounce's zoom rectangle (the `--bass-bounce` option) is
  mapped to the native picture.
- About 15 ms a frame at 1920×1080.

## Alchemy (mpvis.dll)

| what | evidence | status in binary | enhancement idea |
|---|---|---|---|
| **Blur** effect (`CToleranceBlur`, type 2, weight 1.0, has an MMX path) | registered in `AddEffects`, but no render step selects type 2 | fully implemented, never scheduled | add a type-2 render step |
| **SwitchBlur** (`CToleranceBlurSwitch`, type 2, weight 0.2) | same | fully implemented, never scheduled | same step as Blur |
| Render steps of types **5 and 6** | steps 2, 3, 4 and 6 of "Standard Render Cycle" | no effect has these types, so they select nothing (but still use `rand()`) | assign new effects to these slots |
| **SoftSmear**, **StrongPFunc**, **StrongPush** | names in the profiling-timer table (ids 16, 15, 14) | **no code or PDB symbols**: removed before shipping | reinvent only, nothing to recover |
| Bitmap resource **#206** (64×64) | `AllocateD3D` picks #207–#210 by window size | never used | tiny/low-res mode |
| Fullscreen **resolution scale** toggle 0.75 ↔ 1.0 | debug key `$` (`OnKey`) | reachable only through key messages | expose as a quality setting |
| **Freeze schedule** | debug key Space toggles `rd.frozen` | as above | "hold current look" button |
| **Re-randomize Shift** | debug keys `m` / `M` | as above | "next look" button |
| **Freeze frame** / stats overlay | debug keys `l` / `i` | as above | pause button / debug HUD |
| `CMusicalChangeDetector` | `NextSample` discards its result | dead computation | detect song or section changes and start a new render cycle |
| String table names **"Linear Shift" (105)**, **"Stretch Shift" (106)**, **"Shift O' Scope" (109)**, **"Funktional" (110)** | `mpvis.dll` string table | names for the Shift sub-effects (`CTShiftLinear` 0x69, `CTShiftStretch` 0x6a, `CToleranceShiftOScope` 0x6d; `CTShiftSnafu` uses 0x72, so "Funktional" belongs to something else); they are used, but only inside Shift | let the user pick a shift style |
| Shift's **plain path without transitions** | `rd+0x30` makes `PerformShift` use `PerformNonMMXBlurShift` and switches off the 22-step transitions between shift tables | only the constructor writes it (0) | — (documents the flag; port: `RenderData::plain_shift`) |
| Shift **MMX edge artefacts** | `PerformShift`'s first loop never advances its table pointer (rows 0–1 of staging repeat two pixels), the top and bottom rows wrap around and use the centre as the left neighbour, and the last pixel is never written (`docs/re/alchemy-shift.md`) | what everyone saw, since every WMP9 machine had MMX | a "clean edges" option |
| Shift sub-effect **fallback** coordinates (`CToleranceShiftEffect` +0x4c/+0x50) | used for out-of-range results when `+0x4a` is clear | always (0, 0), so out-of-range pixels read from the top-left corner | — |
| **WonderWave's waveform** | `NormalRender` passes `ftol(amplitude) * height` with amplitude in 0.1..0.425, so the amplitude is always 0 and the "waves" are straight lines (`docs/re/alchemy-wonderwave.md`) | bug: the shape code (`CTLevelScale` windows, mirroring) is fully implemented but has no effect | `ftol(amplitude * height)`: real waveforms |
| `CTWaveformRender` smooth segment colours (+0x89) | `OnStartWaveformLine` fades the colour along each segment when set | never set | smoother colour gradients |
| AtomBalls' **second target size** (+0xd8) and **spring mass** (+0x148) | Randomize draws a second size (1 in 15 differs from the first) and sets mass 1.0 | never read; mass is always 1 | let the size spring pull towards a second target, vary the mass |
| Shift's transition **multiplication tables** are indexed from the width on both axes | `iy = width − cy + ny` into a `2·width` table | only fits surfaces no taller than wide, which every original size is; enhanced mode's tall surfaces index from the larger side | — |
| AtomBalls' **re-placement** on resize | SizeChange re-places the ball at random when it is outside the screen | unreachable: `SetBounceRect` has already moved it inside | — |
| **BassBounce's zoom** | writes a zoom rectangle that shrinks on strong beats (RenderData +0x48) | only the DirectDraw presenter reads it, and nothing calls that, so it has no effect | zoom the presented picture with `RenderData::zoom_rect`: the bass bounce as designed |
| Higher internal resolution | DDraw path fixed at 384×288. The D3D path goes up to 1024² by window size | — | render at the canvas size |

## Audio analysis (wmp.dll's Spectrum Analyzer DMO, `wmpvis_core::sa`)

All reproduced by the port and confirmed against the DLL (`docs/re/wmp-spectrum.md`). These change the data
every visualization sees, so a fixed analyser is one switch shared by all of them.

| quirk / bug | effect | fix idea |
|---|---|---|
| **In-place windowing**: the Blackman–Harris window multiplies the sample buffer itself, which then slides by the hop | the 578 carried-over samples (44.1 kHz) are windowed twice, so they barely count | window a copy |
| **Refill from the wrong offset**: after a frame, filling resumes at `start + hop` instead of `start + (2048 − hop)` | frame 1 repeats 446 samples (1470…1915 at 44.1 kHz); later windows are fine but lag | read from the end of the retained samples |
| **Buffer-size dependent framing**: when a hop runs past the buffer end, the window restarts after a fixed skip of `2048 − hop` samples, and a skip longer than the next buffer is dropped instead of carried | fewer frames with small buffers (250-sample buffers: 17.5 frames/s instead of 30) and gaps or overlaps at buffer joins | keep one continuous sample FIFO; frame every `hop` samples regardless of buffering |
| **Timestamps rebased per buffer** (`buffer time − samples in window / rate`) and stepped by truncated `hop·10⁷/rate` | frame times jitter at buffer joins; drift of up to ~1 tick per frame | derive time from a running sample count |
| **Resampler overrun**: averaging non-44.1 kHz bins into 21.53 Hz bins doesn't check the input index inside one output | the top outputs mix in the raw Nyquist value and raw FFT imaginary parts (can be negative) | stop at bin 1023 |
| **Spectrum A/B one-bin offset**: B starts one bin above A (bins 3… vs 2… at 44.1 kHz), and both drop everything below ~43 Hz | sub-bass is missing; the two variants disagree by one bin | start both at the first bin ≥ 20 Hz, or keep bin 1 |
| **Waveform is the oldest 1024 samples** of the 2048-sample window | the waveform lags the spectrum's centre by ~23 ms (more for frame 1) | take the newest 1024, or the centre |
| **> 2 channels**: only two are analysed, but the read pointer advances per analysed channel only | 5.1 audio is read misaligned: garbage spectra | analyse (or downmix) all channels with the correct stride |
| **Spectrum choice inverted**: the host passes `EFFECT_VARIABLEFREQSTEP` itself as `GetTimedLevel`'s flag, and flag 0 selects the raw-spacing spectrum | visualizations that don't declare variable frequency steps (Alchemy, all of them in practice) get bins whose frequencies depend on the sample rate (21.5 Hz each at 44.1 kHz, 23.4 Hz at 48 kHz) | give them the fixed-spacing spectrum A |
| **Frame from the future**: `GetTimedLevel` returns the first frame whose *start* time is ≥ clock + latency | with latency 0 the picture runs up to a hop plus a window (~80 ms) ahead of the sound | pick by window centre, or the latest frame ≤ clock |
| **Repeats and freezes**: the chosen frame stays queued, and the last frame is always kept | renders faster than 30 fps see repeated data; when audio stops arriving (stall, end of a stream with a running clock) the last spectrum stays frozen instead of falling to silence | decay to silence when the clock passes the newest frame |
| **Seek handling**: a backward clock jump drops every frame but the newest one at the next `ProcessOutput` | after seeking back, one stale frame is shown until new audio arrives | flush everything on discontinuities |
| Coarse dB: 255/80 units per dB, an 11-bit mantissa table, 80 dB range, power normalised so that full scale sits near the top | fine detail and quiet signals clip to 0 | — (part of the look; maybe a "high dynamic range" option) |

Fill this in for the other effects and visualizations as they are reverse engineered.

## Bars and Waves (wmp.dll, `wmpvis_core::wmp::Bars`)

See `docs/re/wmp-bars.md`.

| quirk / bug / dormant feature | effect | fix or enhancement idea |
|---|---|---|
| **Modes 0 (20 bars) and 4 (dots)**, and **fade types 2 and 3** (same as 1) | dormant: reachable only through the property interface; no preset uses them, and `DisplayPropertyPage` is `E_NOTIMPL` | offer them as extra presets |
| **Bar-mode argument ignored**: Render passes 1.3 (20 bars), 1.09 (50) or 0 (1024) to the bar routine, which never reads it | all bar modes have the same height curve; the factor looks like a planned log-scale tilt | apply it, e.g. as a per-band gain |
| **Bin 0 counted as 20 Hz**: the bands integrate bins 0…1023 as covering 20…22050 Hz (bin `k` = 20 + k·22030/1024 Hz) | every bar sits about one bin too low; with spectrum B starting at bin 3 the leftmost bars show ~65 Hz content as 20 Hz; the mapping also assumes 44.1 kHz | integrate from the bin that holds each band's start frequency, using the real bin spacing |
| **Random jitter**: every bar that isn't zero gets `rand()·20/0x7fff − 10` pixels (stereo: per channel) | bars twitch by up to ±10 px even on a steady tone; shares the process `rand()` | an option to switch the jitter off |
| **Presets are cumulative**: each preset sets only some properties (e.g. only "Bars" sets peak hold = 4 and bar width = 5, which "Ocean Mist" and "Fire Storm" don't reset) | a preset looks different depending on which presets came before it | let each preset set every property |
| **Band edges rebuilt every frame** when fewer bars fit than requested (compares the requested count, stores the fitted one) | wasted work only | compare like with like |
| **Scope and dots read only the left channel**; dots start at column 1 and stop at column 1023 | the right channel is ignored; wide windows get a partial dot plot | draw both channels; scale to the width |
| **First frame skipped when its time stamp is 0** (the "last time" starts at 0) | one frame late at the start of the stream | start "last time" at an impossible value |
| **Dirty-rectangle presentation** into a window DC repaints outside the drawn area only every 250 ms | old content can linger up to 250 ms outside the drawn area when drawing into a window (not in the port, which models a memory DC) | — |

## Spikes (wmp.dll, `wmpvis_core::wmp::Spikes`)

See `docs/re/wmp-spikes.md`.

| quirk / bug | effect | fix idea |
|---|---|---|
| **Reads the waveform**, only its first 256 of 1024 samples, halved | the rays follow ~6 ms of raw signal, not frequencies; most of each frame's audio is ignored | use all samples (or the spectrum) across the 256 rays |
| **Decay is unbounded**: the stored level keeps falling by `decay` every frame, far below the 64 floor it reports | after a few frames any sample beats the stored level, so rays follow the raw waveform (including below-centre samples, < 64) and the "decay" only shows right after a peak | clamp the stored level at 64 |
| **Colour wraps**: each colour channel is `c − 180 + 4v`, capped at 255 but not floored | "Spike" (`#010000`) cycles its red through 77…255, 0…255 as levels rise instead of fading in | clamp at 0 |
| **Repeated frames skip the 64 floor** (they draw `ftol(stored)`) | paused or repeated frames show different (shorter) rays than live ones | apply the same floor |
| **Rays cover [0, π)**: 256 steps of π/256 starting at 0 | mono: the rightward ray is drawn twice, the leftward one never; stereo leaves a gap on the left | 257 rays, or offset by half a step |

## Particle (wmp.dll, `wmpvis_core::wmp::Particle`)

See `docs/re/wmp-particle.md`.

| quirk / bug | effect | fix idea |
|---|---|---|
| **Present rectangle**: bounds tracked with `if < min … else if > max`, right/bottom edge `min + max + 1` | points drawn in decreasing x (or y) order never update the maximum, so the copied area is too small and points right of or below it are painted over with the background; visible on tall or zoomed-in views, mostly in the first frames | track min and max independently, edge `max + 1` (or blit the whole surface, which is cleared every frame anyway) |
| **Centred horizontally only**: wide surfaces shift by `(W − H)/2`, tall ones not at all | on a tall window the picture sits at the top | also shift y by `(H − W)/2` |
| **One shift for x and y** in the projection (the x shift is stored in both) | harmless for the square screen box it builds | use the y shift for y |
| **Repeated time stamps advance the animation** (the "same frame" flag +0xcc98 is set but never read) | a repeated or stalled `TimedLevel` keeps adding rows and making them fall | skip the update when nothing new arrived |
| **Rotations ignore pause** | paused, the grid freezes but keeps spinning | probably intended; keep |
| **"Rotating Particle" seeds `rand` and starts a 250 ms timer** that does nothing | dead code | drop |
| **Only 50 of 1024 bins** (`1.096` spacing from bin 1), only the top 6 bits (`>> 2`) of each | coarse and treble-blind | more bins / full resolution |

## Plenoptic (wmp.dll, `wmpvis_core::wmp::Plenoptic`)

See `docs/re/wmp-plenoptic.md`.

| quirk / bug | effect | fix idea |
|---|---|---|
| **Beat flash never drawn**: the layer run after every effect detects beats and tints a W/16 radial sprite white→black over a second, but never blits it | no beat response at all | blit the sprite (e.g. Add mode, centred) |
| **Two unused layers** (+0x10aa8, vtable 0x4b8cdde0; +0x108cc8, a textured quad, vtable 0x4b8ce05c) | dead code | reverse engineer and offer as extra presets |
| **Fixed 256×192** (registry `Plenoptic_Resolution` can pick up to 640×480), stretched with COLORONCOLOR | blocky picture | expose the resolution setting; filtered scaling |
| **Vox reads one bin in eight** (`i·2048/w + 1`, bin 0 skipped) and draws its vertical lines on **every second row** | sparse, striped bars | average the bins; plot every row |
| **Sprites placed by their top left corner** | the particle cloud sits half a sprite right of and below its projected position | centre the sprite |
| **No culling behind the camera** (only a zero divisor is skipped) | particles behind the eye are still projected (with flipped coordinates) | skip `w ≤ 0` |
| **Blur runs across row ends** (one linear run from (1,1)) | the left and right edge columns bleed into each other | blur rows separately |
| **Spyro turns the camera when no time passes** (`dt = 0` falls back to 1/60 s) | while the clock stalls the view keeps rotating | use 0 |
| **Preset 7 accepted** by SetCurrentPreset though there are 7 presets (0..6) | the picture freezes with only the black frame redrawn | reject 7 |
| **Random's picks**: Spyro calls no `rand()`, so from a fresh `rand()` state the first two picks are both Spyro (41 % 6 = 18467 % 6 = 5) | the same effect twice in a row | re-pick when unchanged |
| **Spyro's emission steps with `ftol(level/5)`** (1 to 4 pairs a frame, frame-rate dependent like every emitter) | density depends on the frame rate | emit per second |


## Ambience (wmp.dll, `wmpvis_core::wmp::Ambience`)

See `docs/re/wmp-ambience.md`.

| quirk / bug | effect | fix idea |
|---|---|---|
| **`tbl[0]` and `tbl[255]` never initialised** (heap garbage; 0x2f under the harness, `Ambience::set_uninit_table_byte`) | harmless in practice (no pixel is 0 or 255 once the surfaces exist), but `ring(1)` copies it into `ring[0..5]` | write 1 and 254 |
| **Fixed 256×192** (registry `Assault_Resolution` offers up to 512×384), stretched with COLORONCOLOR | blocky picture | expose the resolution; filtered scaling |
| **Unclipped drawing**: `scope` uses the unclipped `line`, polar's dots are unclipped `put`s | scopes with large amplitude (Falloff, Dizzy) wrap into the next or previous row and can write outside the surface on the first and last rows | clip, or use `cline` |
| **Beat peaks wrap**: after a beat both peaks get +10 as a byte, so a peak of 246..255 becomes 0..9 | the next frame is almost always a beat again (double beats on loud bass) | saturate at 255 |
| **Blur leaves the destination border stale** and the presets swap afterwards | edges show the frame before last unless the preset redraws them | copy or fade the border too |
| **Down the Drain's `tbl(1, 0xfe, 0xff)`** maps everything to 1 | its border pass just paints the edges colour 1 (probably meant as a fade) | a real fade amount |
| **drip's step is `(L/256)/L`**, i.e. always 1/256 | the length factor cancels out | — (harmless) |
| **curve/polar mix precisions**: channel 0 uses the 80-bit sine and (in curve) a float-rounded level, channel 1 the stored double | the two halves are not exact mirrors (±1 px) | use one precision |
| **M3 (Falloff) has no radius check**, M5 (Bubble) leaves pixels outside `cy−10` unmapped and would leave the whole map unset when `cy ≤ 10` | negative radii sample the mirrored point | clamp / guard |
| **Random seeds `rand()` with `time()`** every time it is selected | the sequence repeats for selections within the same second, and reseeds the process-wide `rand()` other visualizations share | own generator |
| **The +0x220 variant** (other map slots and constants) is never used under GDI | dead code | offer its maps as extra presets |

## Battery (wmp.dll, `wmpvis_core::wmp::Battery`)

See `docs/re/wmp-battery.md`.

| quirk / bug | effect | fix idea |
|---|---|---|
| **Palette changes show a frame late**: Render takes the surfaces' DCs before `SetEntries` | every fade step lags the picture by one frame | take the DC after the palette step |
| **A fade never reaches its target**: the last step is at t = (total − 1)/total, and the blend truncates | the palette stops just short of the generated gradient, and the gradient never reaches its stops either (`j / (len)`) | finish with t = 1 |
| **`new_palette` sorts only the first m + 1 positions** | gradients are only partly ordered by brightness, and the dark and bright end stops can land anywhere | sort them all, or keep the ends fixed |
| **Blur wraps** horizontally into the neighbouring rows and vertically across the top and bottom edges | trails leak from one edge to the opposite one | clamp or mirror at the edges |
| **CDotPlane reads both channels** whatever `MediaInfo` reported | none for real stereo; mono duplicates anyway | — |
| **CDotPlane's grid size is unchecked** (`dbl1`); the point array is 50×50 | n > 50 reads and writes past the array | clamp (the port does) |
| **Movement transitions depend on RAM** (`PlayerTransitions` defaults to on only with ≥ 500 MB and enough free memory) | Randomization's movement changes animate on one machine and cut on another | make it a setting |
| **Stock preset switches never transition**: the new movement replaces the old one at once (only Randomization uses the 18-step blend) | every preset switch is a hard cut | blend from the old movement's map, as Randomization does |
| **Parameters are parsed by OLEAUT** (`VariantChangeTypeEx`, locale 0x409) | possibly an ulp away from a correctly rounded parse; no difference seen | parse exactly |
| **At most 512×384** (registry `Resolution`: 256×192, 384×288 default, 512×384), stretched with COLORONCOLOR | blocky picture | render at the window size; filtered scaling |
| **`CSwirlShift` calls `rand()` for every pixel** of its map (a ±2 jitter) | ~110 000 calls into the shared generator whenever the map is built | own generator, or no jitter |
| **`CCircleWaveform`'s channels use different cosines** (channel 0 the unrounded one, channel 1 the stored double) and its radius follows spectrum bin 0 (DC) only | the two halves are not exact mirrors (±1 px); the circle hardly reacts to music | one precision; a band average |
| **`CEdgeGradiant` turns round only after leaving 0..=255** | the border flashes 255→0 (value 256) and 0→255 (value −1) at the turns | turn at the ends |
| **`CCosEdgeGradiant` resets its phase to 0 above 2π** instead of wrapping | a small jump in the colour each cycle | subtract 2π |
| **`CSpectrumEdge` pairs `freq0[i]` with `freq1[i + 1]`** for every other `i`, and with `dbl3` ≥ 15 its sum reads the history index as a 16th entry | an odd mix of bins; a junk term in the average | average both channels' bins properly |
| **`CStarburstShift` stores 1 into `dbl3`** when it is 0 in sector mode | the parameter changes under the user | use a local |
| **A palette lock is lost when the surfaces are created**: the Randomizer's size handler ends a message it never showed and restores its saved lock (0) into the shared palette state | a locked preset chosen before the first frame (or before a re-create) drifts to random palettes after its first fade | restore only what was saved; make the stock handler the only one (enhanced mode keeps the lock) |
| **`CJDar` seeds itself before `srand`**: its colour, angle, bouncer position and velocity come from `rand()` in the engine ctor, before FinalConstruct calls `srand(time())` | every session starts `CJDar` identically (from the thread's initial state) | draw them after seeding |
| **The bouncer's box is a fixed 512×352** (`CJDar`; `CGalaxy` sets ±(w, h) each frame it steers, and with `dbl6` ≥ 2 never moves the point at all) | at 384×288 the pivot wanders off the right and bottom of the picture, and the arcs swing far off-screen | use the surface size |
| **`CJDar` mixes odd bins**: its total pairs `f0[2j]` with `f1[2j + 1]`, and each ray's share walks pairs down the two channels laid end to end (`bin[q − 0x3ff] + bin[q]`), an odd mix of bins | ray lengths hardly follow the music's bands | sum one band per ray from both channels |
| **`CJDar` draws a new random length (`rand() % (w/2)`) every frame** | the rays' overall length flickers frame to frame regardless of the music | smooth it, or derive it from the level |
| **An arc treats a vertical offset as angle 0** (0x4b8c2c43 skips `fpatan` when dx = 0) | an arc that starts or ends straight above or below its pivot turns from the wrong angle | use the angle (enhanced mode does) |
| **`CJDar`'s arcs stop short**: t runs to (n − 1)/n · π/2 and the angle to a1 − step, so each arc ends a little before the next ray's point, and the colour never reaches c1 | a tiny gap or kink at every ray | include the end point |
| **New effects test the current movement's +0xac** (never set) before using `rand() % 6` for the pre/post choice, instead of its flags at +0xa8 | the intended "mostly post" rule under some movements never applies: every flags-2 effect is a coin toss | test the flags |
| **Randomization may queue the movement it is leaving**: the pick only skips the current one, and the new current movement's prepare then frees the queued one every frame | that movement is never built ahead: it arrives as a hard cut, and its whole map is built on the switch frame (a stall) | skip both the current and the outgoing movement |
| **Activating Randomization clears the height its timer uses**, and only the surface creation sends it again | after a switch to Randomization the movement timer's minimum drops from 96 to 60 frames; at 384×288 a queued map needs 96, so the change can come early, unfinished: a synchronous build and no transition | keep the size, or wait for the map |
| **Movement objects are shared with the stock presets**: a movement that still has a map at the right size keeps step 18 when queued (resize returns early), and a stock preset frees the map Randomization transitions from | after visiting stock presets, some of Randomization's movement changes cut instead of blending | reset the step on every queue; give Randomization its own instances |
| **Randomization keeps the last preset's palette lock**: its activate never clears E+0x7c | after a locked stock preset, Randomization's palette is frozen | unlock on activation |
| **`CGalaxy`'s `dbl2` is randomized but never read** | a dead parameter (one or two `rand()` calls) | drop it, or use it |
| **`CGalaxy`, `CThingusShift`, `CZoomShift`, `CTrigShift`, `CSinShimmerShift`, `CEdgeFalloffShift`, `CTrigStretchShift` and the second `CLinearShift` appear in no stock preset** | only Randomization shows them | stock presets that use them |

## Values only a parameter panel reaches

The originals never produce these values; a panel (`wmpvis_core::params`) can set
them. The port keeps them in bounds instead of reproducing the crash or the hang.
For every value the originals use, the port's output is unchanged.

| Quirk | Original | Port |
|---|---|---|
| Battery `CEdgeTrace` with `dbl1` < 1 | divides by 0 (`% step`), or loops forever (`p += step`) | step at least 1; marks off the surface (steps 1, 2) are not drawn |
| Battery `CCircleWaveform`'s smoothing `dbl3` < 1 | divides by 0 | draws nothing, as for `dbl3` > 15 |
| Battery `CCircleWaveform`'s circle count, `CJiggyScribble`'s point count | any count; millions take seconds a frame | at most 32 circles, 8192 points (the randomizer picks 1..3 and 300..1300) |
| Spikes with a negative shrink | spikes grow without end and are plotted off the surface | points outside are not drawn |
| Ambience Blender's ring width 0 (M8) | divides by 0 | rings at least 1 pixel wide |
| Plenoptic's zoom below 1 | reads outside its canvas | zoom kept in 1..8; ring radii in ±4 heights |
| x87 `fsin`/`fcos`/`fptan` of \|x\| ≥ 2^63 (huge Battery movement parameters) | the FPU leaves the operand unchanged (C2 set); ±∞ gives NaN | modelled the same way (arguments from 2^31 up are reduced approximately) |
