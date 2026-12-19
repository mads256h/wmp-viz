# Particle (wmp.dll)

Ported as `wmpvis_core::wmp::Particle`; pixel-exact against the original under the harness (see "Verification").
Offsets are from the **object**: the property interface at +0, `IWMPEffects` at +4 (Render's `this`, so its own
offsets are 4 lower).

## Creation

Object map entry: CLSID `{61180810-EF20-11D2-9431-00A0C92A2F2D}`, `CreateInstance` 0x4b8cd670 → 0x4b8cd648 →
0x4b8cd5ec: `new(0xccc0)`, ctor 0x4b8cd3e7 → base ctor 0x4b8cd0af. Vtables: +0 0x4b5ce960 (properties), +4
0x4b5b9f88 (`IWMPEffects`), +8 0x4b625de4, +0x14 0x4b7246b8 (a timer, see below).

| `IWMPEffects` | address | |
|---|---|---|
| Render | 0x4b8cc084 | below |
| MediaInfo | 0x4b8cb9c3 | channel count → +0x44 |
| GetCapabilities | 0x4b5ba035 | 0: spectrum B |
| GetPresetCount | 0x4b8d342b | 2: "Particle", "Rotating Particle" |
| SetCurrentPreset | 0x4b8ccf62 | index → +0xccac |

| property (vt) | setter | field | ctor |
|---|---|---|---|
| +0x20 | 0x4b8cc7d7 | distance `d ≥ 0` (f32): +0xcb10 = −(d − 100), flags "moved" (+0xc9cb) and "dirty" (+0xc9cc) | +0xcb10 = 0 |
| +0x28 | 0x4b8cc881 | gravity → +0xcb14 | 0.01 |
| +0x30 | 0x4b8cc8fe | a new point's falling speed → +0xcb18 | 0 |
| +0x38 / +0x40 / +0x48 | 0x4b8cc97b / 0x4b8cca10 / 0x4b8ccaa5 | rotate about z / x / y (bool) → +0xc9ca / +0xc9c8 / +0xc9c9 | off |
| +0x58 | 0x4b8ccbfe | background colour string → +0xcb1c | 0 |

+0x4c (0x4b8cbe09) turns the rotations off (+0x50, 0x4b8cbe2b) and resets (0x4b8cbd17): rotation matrices to
identity, counters and angles to 0, then distance 100 (so +0xcb10 = −0.0), gravity 0.01, speed 0.

Presets:
- 0 "Particle": colours `0x0000ff, 0xff00ff, 0xff7070, 0xff7000, 0xffff00` (`COLORREF`s, also the ctor's) into the
  table (0x4b8cc695), background 0, then +0x4c.
- 1 "Rotating Particle": table ramps `0xf00080→0xa000a0` (0..7), `0xa000a0→0xa0a000` (8..24),
  `0xa0a000→0xffffff` (25..40); `srand(time())`; a 250 ms timer (+0x14, vt+4); reset (0x4b8cbd17); rotation about x
  on. Nothing in Particle calls `rand()`, and the timer's tick (0x4b793b39) only stops itself.

Colour table (+0xcb4c, 41 entries × 8 bytes), built by 0x4b8cbbbf(from, to, c0, c1): entry `from` = c0, then each
next entry adds `(c1 − c0)/(to − from + 2)` (per byte, `idiv`-truncated) to each byte of the previous one with
8-bit wraparound. The 0x4b8cc695 table: 0..7 c0→c1, 8..17 c1→c2, 18..29 c2→c3, 30..37 c3→c4, 38..40 = c4.

## Data

- Points: 50×50 at +0x674, 0x14 bytes each: `x, y, z, w` (f32) and a falling speed. The array ctor zeroes
  `x..w` (`w = 0` points are never drawn). +0xc9c4: the row written next.
- Camera at +0x68 (0x4b8c8c98): eye/target (overwritten from +0x48 = (64, 57, 51.526) and +0x54 = 0), up
  (0, 1, 0) at +0x80, near −1 at +0x8c, fov 1.0472 at +0x90; view at +0x94, projection at +0xd4, view·projection
  at +0x114, unit eye−target direction at +0x154.
- Matrices (row vectors, row-major, f32): rotations about x/y/z at +0xc9d0/+0xca10/+0xca50, translation at
  +0xca90, product at +0xcad0 = Rx·Ry·Rz·T·(view·projection).

All arithmetic is x87 with 53-bit precision: f32 in memory, f64 on the stack. The matrix product 0x4b8c4b86
sums each element's four products in an element-specific order (`MUL_ORDER` in the port); the point transform
0x4b8c4e09 sums x as k = 3, 2, 1, 0 and y, z, w as k = 3, 0, 2, 1.

## Render (0x4b8cc084)

1. W×H from the RECT; nothing if 0. Stopped: `FillRect` with the background, return.
2. If size or display depth changed: new surface, camera 0x4b8c8d68(eye, target, W, H), product rebuilt.
3. Update 0x4b8cb49d:
   - Unless paused: a new row at +0xc9c4. Bins `b0 = 1`, `b(n+1) = max(ftol(b(n) · 1.096f), b(n) + 1)`; point
     `i` gets `s = spectrum[b(i)]` (stereo: max of both channels) `>> 2`, `y = f32(f32(s) · 0.015f · f32(s))`,
     `x = i − 25`, `z = −25`, `w = 1`, speed = +0xcb18. Row index + 1 (mod 50). Then the other 49 rows, oldest
     first: `z += 1`; if `y > 0`: `t = y − speed` (f64), `y = t < 0 ? 0 : f32(t)`, `speed += gravity`.
     Repeated time stamps are not treated specially (the "same frame" flag at +0xcc98 is never read).
   - Rotations (also when paused): counter + 1; x: `a = f32(n · 0.02094395f)`; y, z:
     `a = n · 6.2831855f · 0.0033333334f` kept in f64, stored f32. Matrix entries `fcos`/`fsin` (x87) stored f32;
     the y and z rotations' first cosine uses the unrounded angle, every other entry the f32 one. At 300 the
     counter and angle reset. Each marks the product dirty.
   - "Moved": translation = direction · +0xcb10.
   - Dirty: product rebuilt.
4. The surface is cleared to the background; points are drawn in memory order: `(X, Y, _, W) = p · product`;
   if `W < 0`: `k = 1/W`, `sx = ftol(X·k) + (W > H ? (W − H) >> 1 : 0)`, `sy = ftol(k·Y)`; inside the surface:
   colour table[clamp(ftol(y), 0, 40)] at (sx, sy).
5. Present: the drawn bounds are tracked with `if (x < minx) minx = x; else if (x > maxx) maxx = x;` (same for
   y), from `minx = W, maxx = 0`. The rect `[minx, minx + maxx + 1) × [miny, miny + maxy + 1)` is copied to the
   window (0x4b5ba705) and the rest is `FillRect`ed with the background (unless the rect equals the window).

### Camera (0x4b8c8d68)

`d = normalize(eye − target)`; `u = normalize(up − d·(d·up))`; `s = normalize(d × u)`; view = columns s, u, d
with translation `−(s·eye), −(u·eye), −(d·eye)` (sums in the code's order). `m = min(W, H)`;
`t = f32(tan(fov · 0.5) · near)` (`fptan`); screen box (0, m)–(m, 0), view box (−t, −t)–(t, t);
`f = f32(near + 0.01)`; scale x = (0 − m)/(−t − t), scale y = (0 − m)/(t + t),
scale z = (near − f)(near − 1000)/((1000 − f)·near·near), shift x = (m·(−t) − 0·t)/(−t − t) (used for y too),
shift z = (near − 1000)·f/((f − 1000)·near). Projection = L · diag(sx, sy, sz, 1) with row 3 = (shift, shift,
shift z, 1), where L is the identity with L[2][3] = −1/near. Normalisation (0x4b8c8bcd): `len = sqrt(x² + y² +
z²)` in f64, each component `f32((1/len) · c)` when `len > 0`.

## Verification

`harness --vis particle` + `wmpvis-refdiff`, all identical: ctor defaults, both presets, every rotation
combination, other distances, gravities and speeds, mono, repeated time stamps, sizes 40×30 … 1920×1080 and tall
(300×700) surfaces, real and random spectra. The present rectangle is what made frame 0 of tall or zoomed
captures differ before it was modelled. The captures catch the y/z rotations' unrounded cosine; summation orders and
`fptan` versus libm `tan` change no pixel in them (the port keeps the original's anyway). Not covered: the
8-bit path, the transparent mode, the background colour property.
