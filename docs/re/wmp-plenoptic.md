# Plenoptic (wmp.dll)

Ported as `wmpvis_core::wmp::Plenoptic` (`crates/wmpvis-core/src/wmp/plenoptic/`); pixel-exact against the
original under the harness (see "Verification"). Offsets are from the **object** unless noted; `IWMPEffects` sits
at +0x69c (Render's `this`).

## Creation

Object map creator 0x4b8ced34 → 0x4b8ced0c → 0x4b8cecab: `new(0x1192e8)`, ctor 0x4b8cea65 → base ctor 0x4b8ce929.
Vtables: +0 0x4b6ff9b8, +4 0x4b696450, +8 0x4b78bddc, +0x690 0x4b78bdd8, +0x698 0x4b638dfc (properties),
+0x69c 0x4b78bda0 (`IWMPEffects`).

| `IWMPEffects` | address | |
|---|---|---|
| Render | 0x4b8ce422 | below |
| MediaInfo | 0x4b8cd82e | channel count → +0x6a8 |
| GetCapabilities | 0x4b8ce370 | 2, or 3 if 0x4b8cdbf1 finds a capable DirectDraw |
| GetPresetCount | 0x4b8cd8d2 | 7 |
| SetCurrentPreset | 0x4b8cd8eb | accepts **0..=7** → +0x6e8 (7 has no layer) |

Presets: Random, Smokey Circles, Smokey Lines, Vox, Flame, Fountain, Spyro. The default is 0 (Random).

The ctor stores `GetTickCount()` at +0x6e0, reads `Plenoptic_Resolution` from the registry into +0x6e4 (default 0),
sets the fade counter +0x6f8 = 0x40 and tests CPUID for MMX (0x4b8d077f → 0x4b9cdd78). Property +0x14 on the
+0x698 interface (0x4b8cdb27) sets the resolution index (0..5): it frees the DIB and clears every layer's
"initialised" flag and clock.

## Render (0x4b8ce422)

1. 0x4b8cda18 copies `TimedLevel` (0x1010 bytes) to 0x4b9ccd60; with one channel (+0x6a8 == 1) channel 0 is
   copied over channel 1 in both arrays. Frame time `dt = (GetTickCount() − +0x6e0) · 0.001` (unsigned
   wrap-around corrected), 0 unless playing; +0x6e0 = now. Then 0x4b8d0d7f measures the level (below).
2. On the first frame or a display depth change: the resolution from table 0x4b9cb438 —
   256×192, 320×200, 320×240, 384×288, 512×384, 640×480 — indexed by the registry value (re-read through the
   property), goes to 0x4b9cdd70/74; a bottom-up 32 bpp DIB section of that size is created (zeroed), and the
   main canvas (+0x708) is reset (mode Set, fade 0) and pointed at its bits.
3. State playing: fade counter = 0x40, then 0x4b8ce169. Paused or stopped: if the counter is < 1, FillRect the
   whole rectangle black and return (the canvas is kept); else counter −= 1 and the main canvas is blurred in
   place (0x4b8cf117 with source = destination) with its current fade amount.
4. `SetStretchBltMode(COLORONCOLOR)` and StretchDIBits of the DIB to the RECT. With a window DC there is timing
   logic choosing between StretchDIBits and a DirectDraw path (0x4b8ce22d) and interlacing through
   ExcludeClipRect; neither changes pixels. The harness's memory DC takes the plain path.

### 0x4b8ce169: choosing the layer

Random (+0x6e8 == 0): when the timer +0x6f0 is not > 0 it is set to 120 s and `+0x6ec = rand() % 6`; then
timer −= dt. Otherwise +0x6ec = preset − 1. Layers (each `{vtable, …, ready byte +8, clock double +0x10}`,
vtable `[init, render]`, run through 0x4b8cdcaf: init on first use with clock = 0, render(main canvas),
clock += dt):

| +0x6ec | layer | object | vtable | init / render |
|---|---|---|---|---|
| 0 | Smokey Circles | +0xe6538 | 0x4b8cde1c | 0x4b8d1394 / 0x4b8d1415 |
| 1 | Smokey Lines | +0xf88f8 | 0x4b8ce15c | 0x4b8d157d / 0x4b8d1587 |
| 2 | Vox | +0x108cb0 | 0x4b8cea58 | 0x4b8d157d / 0x4b8d1ffd |
| 3 | Flame | +0x42df8 | 0x4b8cde84 | 0x4b8d24e5 / 0x4b8d16bd |
| 4 | Fountain | +0x73ef0 | 0x4b8cdeec | 0x4b8d2712 / 0x4b8d1a75 |
| 5 | Spyro | +0xa4fe8 | 0x4b8cdf74 | 0x4b8d294d / 0x4b8d1d02 |
| — | (after every frame) | +0xd60f8 | 0x4b8ce12c | 0x4b8d11e5 / 0x4b8d1255 |

Never reached: +0x10aa8 (vtable 0x4b8cdde0, 0x4b8d0f81 / 0x4b8d20b9) and +0x108cc8 (vtable 0x4b8ce05c,
0x4b8d2057 / 0x4b8d2b7a, a textured quad through the polygon filler 0x4b8d0495). Not reverse engineered further.

The last layer (0x4b8d1255) keeps a beat time (0x4b9cdd79 set → clock copied), picks one of 32 colours
white→black by `ftol((clock − beat) · 30)` and tints its own W/16 radial sprite with it, which nothing ever draws.
Its only visible effect is a black frame around the main canvas: four lines (0,0)→(1,0)→(1,1)→(0,1)→(0,0) in the
canvas's current mode (always Set).

### Level and beat (0x4b8d0d7f)

`level = sqrt(Σ((w₀ − 128)² + (w₁ − 128)²) / 2048)` over the 1024 waveform samples (0x4b9cdd80, a double).
The beat test (truncated level rising then falling, peak − valley > 2·valley) only feeds the dead sprite.

## Canvas (class at 0x4b8cd6e5)

+4 w, +8 h, +0xc bpp (always 32), +0x37c bits, +0x380 plot mode, +0x384/+0x388 tint on/colour,
+0x38c a 256×256 table `a·b/256`, +0x1038c fade byte. Pixels are DIB dwords, rows bottom-up.

| method | |
|---|---|
| 0x4b8cf3ce plot(x, y, c) | no clipping. Mode 0 stores the dword, 1 adds bytes with saturation (`paddusb` with MMX, all four bytes; three without), 2 averages the three colour bytes |
| 0x4b8cfa59 line(x0, y0, x1, y1, c) | points in [0, 1]: `ftol(x·(w−1))`, `ftol(y·(h−1))`; Bresenham starting with error `−major` |
| 0x4b8cfbc2 vline(x, y0, x, y1, c0, c1) | `|y1 − y0| / 2` pixels at **every second row**, RGB stepped from c0 by `(c1 − c0) / (len/2)` in doubles, alpha c0's |
| 0x4b8cf117 blur(dst) | for the linear run of pixels from (1, 1) to the second-to-last of row h−2: average of the four neighbours minus the source's fade, per byte, floored at 0. Edge columns therefore read the neighbouring row's far end. With `dst == self` it runs in place |
| 0x4b8cefa5 zoom(dst, z) | `self` magnified by z about the centre, nearest neighbour in 21.11 fixed point: step `ftol(2048/z)`, start `ftol(−(w/2)/z·2048 + (w/2)·2048) + 0x400` (same for y) |
| 0x4b8cf528 blit(dst, x, y) | top left corner at `(ftol(dst.w·x), ftol(dst.h·y))`, clipped by IntersectRect; by the sprite's mode: 0 copies, 1 adds `tint·src/256` (or src, tint off) with saturation, 2 averages `tint·src/256` (tint always) with dst. Alpha is left alone |
| 0x4b8d07ad gradient(c0, c1, out, n) | n colours, each byte stepped by `(c1 − c0)/n` in doubles from c0, truncated |
| 0x4b8d0e5e radial | fills 0, then grey `ftol(255 − 255·d/m)` where `d/m ≤ 1`, m = the smaller half side |
| 0x4b8d00f7 | takes another canvas's size, reallocating (`operator new`, not cleared) if it changed |

## Layers

**Smokey Circles** (0x4b8d1415): own canvas C, mode Average. Main fade 4, blur main → C. Colours from two
1024-entry ramps (four 512-entry gradients, there and back: blue↔yellow, green↔orange), indices
`ftol(clock/120·1024) & 1023` and `ftol(clock/120·1126.4) & 1023`. Four waveform circles (0x4b8d013a: 1024
segments, angle `i·2π·(1/1024)`, radius `w[ch][i & 1023]·r/256`, `x = fcos·rad + cx`, `y = fsin·rad + cy`):
(0.35, 0.5, r 0.25 and 0.255, channel 0) and (0.65, 0.5, same, channel 1). Then C is zoomed ×1.05 into main.

**Smokey Lines** (0x4b8d1587): C in mode Add, same blur, four waveform lines (0x4b8d0219: x from `cx − w/2`
by `w/1024`, `y = s·h/256 + cy − cy/2`) at y 0.25/0.26 (channel 0, 0xffa00000) and 0.75/0.74 (channel 1,
0xff0000a0), zoom ×1.03.

**Vox** (0x4b8d1ffd): main mode Set; 0x4b8d02fd draws spectrum bars from the centre column outwards (left:
channel 0, right: channel 1), bar i reads bin `ftol(i · 2048/w) + 1`, half-height `v · h/512`, each a vline up and
one down from the centre row in 0xffffa000 → 0xffffff00. Then main fade 4 and an in-place blur.

**Flame / Fountain / Spyro** share one class shape (Spyro's fields after +0x42c are 0x1c further on):

- init: particle list (+0x18: array, count, capacity +0x24) emptied; a W/32 radial sprite tinted red (Add) then
  yellow (Average) onto black gives the orange sprite (+0x42c, mode Add); a plain radial sprite (+0x107cc, Add)
  for the reflection; palette +0x2c = black→yellow (64), yellow→red (64), black→blue (128); camera (+0x20b70)
  0x4b8d2f25(1, 1): projection with `tan(1.2f)`, `tan(1.05f)`, 1.0344827586206897, −1.0344827586206897, rotation
  identity, viewport centre and scale 0.5; eye (0, −0.9, 1) (Fountain −0.7), target 0; rotation by (0.7, 0, 0).
- particles (0x58 bytes): position, velocity, acceleration, age, lifetime. Step (0x4b8d0aa0): age += dt,
  vel += acc·dt, pos += vel·dt. The list steps last to first, removing particles with `age > life` by moving
  the last one into the gap (0x4b8d0d26). A full list drops new particles (0x4b8d0bee).
- each frame, after the layer's own part, every particle (last first) is projected (0x4b8d300a: `+target`,
  rotation, `−eye`, projection, divide by the third component unless 0, viewport) and the orange sprite is blitted
  there tinted `pal[ftol((life − age)/life · 127)]` (127 if life is 0); then y is negated and the reflection
  sprite blitted tinted `pal[idx + 128]`. Last, the main canvas is faded (Flame 4, Fountain 12, Spyro 10) and
  blurred in place.
- y grows downwards; 0x4b8d0b02 is the floor at 0: particles slower than 0.01 within 0.1 of it stop, those below
  it are reflected with `vy` negated and the velocity halved.

Flame (0x4b8d16bd, capacity 200, 6 a frame): position = random unit vector · 0.2 · level/64, y − 0.5; velocity =
random unit vector · 0.2; lifetime `rand()·3/32767` (seven `rand()` calls a particle). Then each particle's
acceleration: y = `−0.15/√(x² + z²)`, at most −0.4 (−0.4 at the axis); x, z = −(x, z) · min(10·√(x² + z²), 2).
Then step.

Fountain (0x4b8d1a75, capacity 1000, 16 a frame): first frees room for 16 (0x4b8d0c7f: removes every particle
with the greatest age until enough are gone). Emits only when `level · 0.2 ≥ 0.1`: for k = 16..1, angle
`k·2π/16 + rand()/32767·2π/16`, velocity `normalize(cos, −1, sin) · 0.47` with y replaced by `−0.3 − level/7`,
acceleration y 6, lifetime 2. Then step and floor.

Spyro (0x4b8d1d02, capacity 1000): `n = min(1 − ftol(−0.2 · level), 4)` pairs from the emitter angle +0x440
(velocity as Fountain's, lifetime 4, the second of each pair with x and z negated), angle += `0.5/60 · 2π` a
pair. Step, then the camera turns about y by `dt · 0.1 · 2π` (by `1/60 · 0.1 · 2π` if that is 0), then the floor.

## Port

- 256×192 only (the default resolution); the host scales the frame. The DIB's bottom-up rows are flipped when the
  frame is presented.
- The time comes from `set_clock` (the harness's `GetTickCount`) or the time stamp.
- The dead layers, the beat test and the MMX/non-MMX split are not modelled (both paths give the same colour
  bytes).
- Canvases start zeroed instead of uninitialised; the uninitialised parts (the blur's border rows of the layer
  canvases) are never read by the zooms.

## Verification

`wmpvis-refdiff` against harness captures at 256×192, where StretchDIBits copies 1:1. All identical:

- every preset (0..7) 120 frames of synthetic levels; presets 1–6 on 360 frames of real analysis
  (`sa-mix-1-B`); mono (`--channels 1`, `sa-mono-B`) for Smokey Circles, Vox, Flame, Spyro.
- Random at 1 fps (switches Spyro → Flame at 240 s with state kept), 2 fps, 60 fps; Spyro at 5 fps.
- Pause and stop (`--states 40:1,60:2,90:0,180:2`): the 64-frame fade, the black frames and resuming, for Vox
  and Spyro.

Not covered: Fountain's make-room path (needs over 984 live particles); other resolutions.
