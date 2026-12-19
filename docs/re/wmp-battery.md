# Battery (wmp.dll)

Ported as `wmpvis_core::wmp::Battery` (`crates/wmpvis-core/src/wmp/battery/`): the engine, every movement the
stock presets use, and the effects except `CJDar` and `CJiggyScribble` (and `CGalaxy`, which no stock preset
uses). The presets made only of ported components are pixel-exact against the original under the harness at the
default 384×288 (see "Verification"). Randomization (preset 0) and transitions between movements are not ported
yet.

Offsets are from the **object** unless noted. The engine E sits at obj+4 and its offsets are given from E.
`IWMPEffects` sits at obj+0xcf8.

## Creation

- Object map creator 0x4b8bf269: `new(0xf34)`. The ctor is 0x4b8beda5 and its base ctor is 0x4b8bec84.
- FinalConstruct 0x4b8bd1d9 does four things:
  - calls `srand(time())`;
  - loads the presets: E vtable [1] (0x4b8be12d) calls 0x4b8c0204, which walks the subkeys of
    `HKCU\Software\Microsoft\MediaPlayer\Battery\Presets`. The randomizer is always preset 0;
  - sets the current preset (+0xd10) to 0;
  - activates preset 0.
- The resolution table at 0x4b9c8b60 holds 256×192, 384×288 and 512×384. Its index at +0xd24 defaults to 1, so
  the picture is **384×288**.
- The engine (ctor 0x4b8c194e) holds:
  - +4: the randomizer;
  - +0x18: the list of 10 effects;
  - +0x28: the list of 15 movements (`CLinearShift` is created twice);
  - +0x3c, +0x40: w and h;
  - +0x74, +0x78: surface A (the picture) and B (scratch);
  - +0x7c..: the palette state.
- Each component class exists **once in the engine**, and presets refer to the shared instance. A component keeps
  its state (for example the dot grid's points) when the preset changes.

| `IWMPEffects` | address | |
|---|---|---|
| Render | 0x4b8be55b | below |
| MediaInfo | 0x4b8bcd6b | |
| GetPresetCount | 0x4b8bd336 | the list count at +0x14 |
| SetCurrentPreset | 0x4b8bd35f | if the index changed: old preset vt+0x10 (deactivate), store it, +0xf2c = 1, new preset vt+0xc (activate) |
| GetPresetTitle | 0x4b8bd2dc | |

## Surfaces and present

The surfaces are created on the first Render (0x4b8be347 → 0x4b8be06e):

- `DirectDrawCreate`, then `SetCooperativeLevel(NORMAL)`.
- An 8-bit palette from E+0x490.
- Two P8 system-memory offscreen surfaces on client memory. The pitch is w and rows run top-down. Both are
  filled with **0**.
- Each preset then gets vt+0x14(w, h).
- 0x4b8be347 also reads `PlayerTransitions`, `FullscreenTransitions` and `Enable` from the registry. The
  `PlayerTransitions` default depends on memory: TotalPhys ≥ 500001 KiB and AvailPhys > w·h·0x48.

Present (surface vt+0xc, 0x4b8c29d9) does a `StretchBlt(SRCCOPY)` from the surface's DC with `COLORONCOLOR`.
There is no flip.

Render takes both surfaces' DCs (0x4b8c2a4c) **before** the palette step. The DC keeps the colour table it was
created with, so **a palette change shows one frame late**. The port presents through the palette as it was at
the start of Render.

## Render (0x4b8be55b)

- **Playing:** the stop counter +0xf30 = 300. Then 0x4b8be50b runs the palette step, and if it changed the
  palette, calls `SetEntries(0, 0, 255)`. Then the current preset's vt+0x20, then present.
- **Paused:** present only.
- **Stopped:**
  - When the counter is < 1: `FillRect` with palette entry 1 as a `COLORREF`.
  - Otherwise:
    1. Build a temporary fade (0x4b8bfcf9: identity table, then `tbl(0, 255, 1)` and `ring(1)`).
    2. Blur with it.
    3. Decrement the counter.
    4. Draw lines in index 1 along the top, bottom, left and right edges (0x4b8c2a8a: Bresenham; x0 is in
       `edx`, then y0, x1, y1 and the colour on the stack).
    5. Present.

## Palette (engine)

Fields:

- +0x7c locked
- +0x7d auto (1)
- +0x80 countdown (0)
- +0x84 dirty
- +0x85 fading
- +0x86 forced
- +0x88 total
- +0x8c remaining
- +0x90 the colours the fade starts from
- +0x490 the palette in use (`PALETTEENTRY`: R, G, B, flags). It starts as a **blue ramp (0, 0, i)**.
- +0x890 the target

All three colour arrays hold 256 entries. The blend is 0x4b723888 (Ambience's): `a + trunc((b − a)·t)` per
byte.

Step (0x4b8c0be1):

```
if dirty: dirty = 0; forced = 1; start(25)
if locked and not forced: return false
if fading:
    t = total < 1 ? 1 : f32((total − remaining) / total)
    pal[k] = blend(from[k], target[k], t)
    if --remaining < 1: forced = fading = 0; if auto: countdown = rand() % 600
    return true
if auto and --countdown < 1: new_palette()
return false
```

`start(n)` (0x4b8bf8fd) copies the palette into `from`, then sets total = remaining = n and fading = 1.

new_palette (0x4b8c040c):

1. Draw r1, r2 and r3. Sort descending if `r2 % 10 == 0`. Then `m = r3 % (r1 % 10 ? 4 : 10)`, which gives
   n = m + 2 stops.
2. Stop 0 is dark: three draws `% 32`, the first being the high byte. Stop 1 is bright: `255 − rand % 32`
   three times. Each further stop draws three bytes `% 256`.
3. The key is the sum of a stop's three bytes. An exchange sort runs over the first m + 1 positions only
   against all later ones.
4. Then 0x4b8c0373(rand() % 250 frames):
   - Segments of `256 / (n − 1)`; the last one ends at 255.
   - 0x4b8bf89f fills target[s..=e] with blend(c_i, c_i+1, f32(j / (e − s + 1))).
   - Then the fade starts.

## Preset (registry, 0x694 bytes)

The +4 interface's vtable is 0x4b6054c0. Activate (0x4b8c30eb) does the following:

- 0x4b8c2eb4 clears the timers.
- On the preset's fade object at +0x14 it builds `tbl(0, 255, 1)` (0x4b8bf3c7: `tbl[i] = clamp(i − 1, 1,
  255)`) and `ring(1)` (0x4b8bf426: `ring[s] = tbl[s / 5]`, with 0 → 1 and 255 → 254). The result is
  `ring[s] = max(s / 5 − 1, 1)`.
- Load (0x4b8c43ae) reads `PreShiftCount` and `PostShiftCount` and each class name. The component is the engine's
  shared instance. Its parameters are read by 0x4b8c0927:
  - `dbl1..8` are strings converted with `VariantChangeTypeEx(VT_R8, 0x409)`;
  - `bstr1..4` are read as well;
  - then vt+8 ("parameters changed") is called. It does nothing for effects. For movements (0x4b8bf7ca) it
    clears the row counter and the built flag.
- The current shift goes into the holder at +0xc via 0x4b8c0136.
- `PaletteLocked` goes to E+0x7c. A locked preset's `Palette` (1024 bytes) goes to the target, and dirty is set.
- The preset ctor sets its pause flag (+0x655). Its re-randomize timers therefore never run, and a registry preset
  makes no `rand()` calls itself.

Render (0x4b8c36c1) runs the timers, calls the object at +0x61c (vt+0x18) if there is one, then frame. After
that comes the optional help or info text.

Frame (0x4b8c482c), in this order:

1. The pre effects: vt+0x10(levels, engine). An effect is skipped when `effect.flags & movement.flags` is
   non-zero (flags are at +0xa8).
2. The holder applies the movement (0x4b8c016f).
3. The post effects.
4. The fade object blurs the picture (0x4b8bfd46).

## Blur (0x4b8bfd46)

Swap A and B, then `A[p] = ring[B[p−1] + B[p+1] + B[p−w] + B[p+w] + B[p]]`. The neighbours **wrap**:

- left and right run on into the previous and next row;
- row 0's upper neighbour is row h − 1, and the last row's lower neighbour is row 0;
- pixel 0's left neighbour is pixel w − 1;
- the last pixel's right neighbour is `p − w + 1`.

## Movements (shift base, ctor 0x4b8bfef4)

Fields:

- +8..+0x48 dbl1..8
- +0xa8 flags (0)
- +0xb0, +0xb4 w and h
- +0xb8, +0xbc cx = w >> 1 and cy = h >> 1
- +0xc0 the map
- +0xc4 18 transition maps
- +0x10c the transition step (18)
- +0x110 the hold (15)
- +0x114 built
- +0x115 syncing
- +0x118 the next row
- +0x11c an off-surface coordinate keeps the pixel's own (1)
- +0x120, +0x124 otherwise the coordinate used instead (0)
- +0x128 the previous movement

Vtable: [2] parameters changed, [3] randomize, [5] resize (0x4b8bffcb), [6] build 3 rows (0x4b8bf605),
[7] prepare (0x4b8bf73e), [8] displace.

- **Prepare (0x4b8bf73e):** on a size change, resize. If the map is not built: step = 18, free the transition
  maps, then build rows until done (so the first build never transitions). Then the previous movement is resized
  to 0×0.
- **Build:** for each row y and each x, `(sx, sy) = displace(x, y)`. Each axis is checked separately; an
  off-surface coordinate is replaced as +0x11c says. Then `map[y·w + x] = sy·w + sx` (0x4b8bf515). While a
  transition is running, 0x4b8bf515 also fills the 18 transition maps by interpolating from the previous
  movement's map with `ftol(k · 0.0526…)`. That path is **not ported**.
- **Apply (0x4b8c016f):**
  1. Prepare.
  2. Swap A and B.
  3. Get the map from 0x4b8bf4b3. During a transition it is `trans[step]`, and the step advances after a random
     hold of `rand() % 15 + 1` frames. Otherwise it is the final map.
  4. `A[i] = B[map[i]]`.

Polar helpers:

- 0x4b8bf7de: `dx = cx − x`, `dy = cy − y`. `θ = fpatan(dy, dx)` is stored as a double, and
  `r = sqrt(dy² + dx²)` uses integer squares.
- 0x4b8bf82b: `y = ftol(fsin θ · r)` and `x = ftol(fcos θ · r)`. The result is `((w − cx) − x, (h − cy) − y)`,
  which is mirrored through the centre.

### CRingSpinShift (ctor 0x4b8c5d48, vtable 0x4b8c5d98)

- The ctor clears +0x11c, so off-surface coordinates become 0.
- Randomize (0x4b8c5dc1): `dbl1 = f32(rand · 3.051851e-05 · 0.1 − 0.05)` and
  `dbl2 = f32(rand · 3.051851e-05 · 0.8)`.
- Displace (0x4b8c5e1d), with all intermediates in doubles:
  ```
  (θ, r) = polar(x, y); d = (h >> 1) · dbl2; if d == 0: d = 9.999999747378752e-05
  inv = 1 / d; i = ftol(inv · r); fr = r − i · d
  r' = r − inv · fr · fr; θ' = θ + dbl1 → cartesian(θ', r')
  ```

### The other movements

Ctors clear +0x11c (off-surface → 0) for `CRingSpinShift` and `CStretchShift`; the others keep the pixel's own
coordinate. `CTileShift` has flags 1, so pre effects with flags 1 (the edge effects) are skipped under it. All
intermediates are doubles; `q` is `r / (w >> 1)`.

| class | displace | what |
|---|---|---|
| `CLinearShift` | 0x4b8c5a6e | `(x + ftol(dbl1), y + ftol(dbl2))` |
| `CStretchShift` | 0x4b8c5f86 | `n = ftol(h·dbl2)`, `q = w < 2 ? 0 : r/(w>>1)`; `r' = r − n·q·q·q`, `θ' = q·dbl1 + θ` |
| `CTileShift` | 0x4b8c60b1 | `t = h·dbl1` (0 → 1e-4), `inv = 1/t`; per axis (y first) `f = c − ftol(inv·c)·t`, `v = inv·f`, `c' = c − ftol(v·v·v·f)` |
| `CStarburstShift` | 0x4b8c667d | `n = ftol(h·dbl2)`. dbl4 == 0: `q = fsin(ftol(dbl3)·θ)·q`, `r' = n·q³ + r`. Else (dbl3 == 0 is stored as 1): `ftol(θ / (6.28/dbl3))` odd → `r' = n·q³ + r`, even → `r − n·q³`. `θ' = q·dbl1 + θ` |
| `CSwirlShift` | 0x4b8c683d | `x += ftol(fsin(dbl3·6.28/h·y)·dbl2)`, `y += ftol(fcos(dbl3·6.28/w·x)·dbl2)` (the original x, y); polar of that; `θ' = θ + dbl1`, `r' = r − fsin(θ'·dbl3)·dbl2`; cartesian; then `d = rand() % 4 − 2` is added to y and x, negated for the original y < cy and x < cx respectively. **`rand()` once per pixel.** |
| `CTwirlocity` | 0x4b8c69f0 | `s = h·0.5f`; `v = dbl3 == 0 ? (s ≠ 0 ? r/s : 0) : (r ≠ 0 ? s/r : 0)`; `θ' = fcos(v·π·dbl1)·dbl2 + θ` |
| `CShiitake` | 0x4b8c6bf9 | `r' = r + dbl1`; `u = cy ≠ 0 ? 2π·r'/cy : r'` (2π as f32); `θ' = fcos(u·dbl4)·dbl2 + θ + u·dbl3` |

## Effects

Lines are 0x4b8c2a8a (Bresenham: `x0` in `edx`, then y0, x1, y1 and the colour on the stack; x-major when
`|dx| > |dy|`, the error steps when it exceeds the major delta) or the clamped 0x4b8c2bc1, which clamps all four
coordinates into the surface first. The edge effects draw the border as four lines: top, right, bottom, left.

| class | flags | render | what |
|---|---|---|---|
| `CEdgeTrace` | 1 | 0x4b8c6ef6 | `p = max((p + 1) % ftol(dbl1) + 3, 3)` (+0xb0). Dashes `f5 ff ff f5` with `f5 f5` under the middle, every dbl1 pixels, clockwise: top (from x = p), right, bottom, left; after each side `p −= side length`, and `p < 3` adds one step |
| `CEdgeGradiant` | 1 | 0x4b8c7196 | value +0xb0 (0), direction +0xb4 (1): if the value is outside 0..=255 the direction flips, then value += direction; the border in its low byte |
| `CCosEdgeGradiant` | 1 | 0x4b8c7271 | `φ += dbl1`, reset to 0 above 2π (f32); the border in `ftol(fcos φ · 253 + 1)` |
| `CWaveEdge` | 1 | 0x4b8c734b | dbl1 == 0: waveform, else spectrum. Top row x < w − 1 = ch0[x % 1024], bottom row = ch1; left column y < h − 1 = ch0[y % 1024], right = ch1 |
| `CSpectrumEdge` | 1 | 0x4b8c7464 | only if dbl2 ≠ 0, dbl3 > 0, `ftol(dbl3) ≤ 15`, `ftol(dbl2) < 1023`. `idx = (idx + 1) % ftol(dbl3)` (+0xec); `hist[idx] = Σ freq1[i + 1] + freq0[i]` for even `i < dbl2`; `c = ftol(Σ_{j < dbl3} hist[j] / (dbl3·dbl2))`; dbl1 == 0 → `255 − c`, dbl1 > 5 → `ftol(c·0.9f)` |
| `CCircleWaveform` | 2 | 0x4b8c766f | below |
| `CDotPlane` | 2 | 0x4b8c560b | below |

### CCircleWaveform (ctor 0x4b8c88f9)

+0xb0 radius offset (20), +0xb4 orbit angle (f32, 0), dbl2 = 1 by default.

- `R = ftol(freq0[0] · (1/256) · (h >> 1))`, used as f32.
- For each of `ftol(dbl2)` circles k: centre (w/2, h/2), and when there is more than one, plus
  `ftol(fcos(a)·(w >> 3))`, `ftol(fsin(a)·(w >> 3))` with `a = 2π/dbl2·k + angle`.
- dbl3 is clamped to 1 (stored); `count = ftol(dbl3·1024)`. For i < count: `f = i / f32(count)`, `θ = f·π`.
  Colours by `ftol(dbl1)`: 0 `|s − 128| << 1` (as a byte), 1 the sample, 2 0xff, 3 `v = ftol(f32(f)·768)`,
  `v`, or `255 − v` when `(v/256)` is odd; other modes keep the previous colours (0 at first).
- Channel 0: `r = R·(s0/256) + 20`, point `(ftol(fcos θ · r) + cx, ftol(r · sin θ) + cy)` with the unrounded
  cosine. Channel 1: `(ftol(cos θ · r) + cx, cy − ftol(r · sin θ))` with the cosine stored as a double. From
  i = 1 on, clamped lines from the previous point in each channel's colour.
- After all circles: `angle += π/64` (f32).

## CDotPlane (0xc690 bytes, ctor 0x4b8c585d, vtable 0x4b5b8b84)

This is Particle's grid (see `wmp-particle.md`) as an effect. The camera at +0xd4 is the same object (0x4b8c8c98
and 0x4b8c8d68), and so are the matrix product 0x4b8c4b86, the point transform 0x4b8c4e09 and the rotations.

Parameters:

- dbl1 is the grid size n (the points array is 50×50 with a row stride of 50).
- dbl2's bits 0, 1 and 2 turn on rotation about x, y and z.
- dbl4 is overwritten on a size change.

The flags are 2. Randomize (0x4b8c4f9a): `dbl1 = rand() % 28 + 20`, and dbl2 gets bit 2 if `rand % 4`, bit 1 if
`rand % 4`, and bit 0 if not `rand % 4`.

Render (0x4b8c560b):

1. On a size change:
   - Eye = (f32(w / 2), f32(h / 2), f32(h / 2)) and target = 0.
   - Distance +0xc63c = f32(w · 0.6f).
   - Set the "moved" and "dirty" flags.
   - Camera look(eye, target, w, h).
   - The product is rebuilt with the translation still at zero.
2. Update (0x4b8c504a), the same as Particle with n in place of 50:
   - New points are `x = i − n / 2`, `y = f32((s >> 2) · 0.015f · (s >> 2))` and `z = −(n · 0.5)`.
   - **s is the maximum of both channels whatever `MediaInfo` said.**
   - The row index advances mod n, and the other n − 1 rows age.
   - Then the rotations, the translation (direction · distance) and the product (Rx·Ry·Rz·T·VP).
3. Points are drawn in memory order, row by row, as index **0xfe** into A, where `W < 0`:
   - `sx = ftol(X · (1/W)) + (w > h ? (w − h) >> 1 : 0)` and `sy = ftol((1/W) · Y)`;
   - the point must land inside the surface.

## Verification

Run `harness --vis battery --preset 1` at 384×288 and compare with `wmpvis-refdiff`. All of these are identical:

- `bat-p1`: synthetic levels, 120 frames.
- `bat-long`: synthetic levels, 3000 frames, which covers several palette changes.
- `bat-show` and `bat-mix`: sa-mix, 360 frames.
- `bat-mono`: mono.
- `bat-rand`: random spectra with seed 777.
- `bat-states` and `bat-states2`: pause, stop through the whole 300-frame fade into the fill, and resuming
  (1300 frames).

The first frames show no dots because the first points are not yet in view. The palette's first fade starts on
frame 0, and it shows from frame 2.

Presets 2, 4, 8, 11, 12, 14, 16, 19, 23 and 24 (sa-mix, 360 frames each) are identical as well.

Not covered yet:

- the presets that use `CJDar` or `CJiggyScribble`;
- Randomization;
- preset switches (transitions);
- other resolutions;
- the help and info text.

`PlayerTransitions` depends on the machine's RAM, so a switch may or may not animate.
