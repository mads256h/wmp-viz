# Battery (wmp.dll)

Ported as `wmpvis_core::wmp::Battery` (`crates/wmpvis-core/src/wmp/battery/`): the engine, all 15 movements and
10 effects, the 25 stock presets and Randomization (preset 0) with its transitions between movements. All are
pixel-exact against the original under the harness at all three resolutions, including switches between presets
and resolutions (see "Verification"). Not ported: the keyboard commands with their help and information text.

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
- The resolution table at 0x4b9c8b60 holds 256×192, 384×288 and 512×384. The ctor sets the index at +0xd24 to
  1 and the engine's size (E+0x3c/+0x40) from it. See "Resolution".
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
There is no flip. Into a window of another size, XP picks the source pixel under each destination pixel's
centre, `⌊(2i + 1)·s / 2d⌋` per axis, except that sizes one apart are copied straight across
(`wmpvis_core::gdi`, measured on a real XP; Wine picks others).

Render takes both surfaces' DCs (0x4b8c2a4c) **before** the palette step. The DC keeps the colour table it was
created with, so **a palette change shows one frame late**. The port presents through the palette as it was at
the start of Render.

## Resolution

Battery picks its render size from three; the window always gets the picture through `StretchBlt`.

- The interface at obj+0xcf4 (vtable 0x4b78b768, just before IWMPEffects at +0xcf8) has, after IUnknown:
  - `GetResolutions` (0x4b8bd045): count 3 and the table at 0x4b9c8b60;
  - `GetResolution` (0x4b8bd6c7): `HKCU\Software\Microsoft\MediaPlayer\Battery\Resolution`, default 1,
    anything above 2 read as 2, kept at obj+0xd24 (the interface's +0x30);
  - `SetResolution` (0x4b8bd747): E_INVALIDARG outside 0..=2. A new index is written to the registry, then
    0x4b8be347 runs at once through the vtable at obj+0xc98.
- 0x4b8be347 is the same routine the first Render uses to make the surfaces. In windowed mode it sets the
  engine's size from `GetResolution` (fullscreen: the size it is given), reads the transitions settings, and
  calls 0x4b8be06e. That makes both surfaces again, filled with 0, and sends every preset the size (vt+0x14):
  - movements are resized on their next use and rebuild their maps (the old transitions are dropped);
  - the Randomizer stores the new height, so its movement timer minimum becomes `max(60, h/3)` again (64 at
    256×192, 96 at 384×288, 128 at 512×384), and loses the palette lock (see "Surfaces and present").
- The registry value persists, so the next Battery starts at that size. The harness deletes it before each run;
  `harness --resolution F:R` calls `SetResolution(R)` before frame F. The port takes the same calls through
  `Visualization::set_resolution`.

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

**The lock is lost if the preset was chosen before the first frame.** Render creates the surfaces lazily
(0x4b8be347 → 0x4b8be06e) and then passes the size to every preset (vt+0x14). The stock presets' handler
(0x4b8c310d) saves E+0x7c, calls the common one (0x4b8c2ef3) and restores it. The Randomizer's vt+0x14 is the
common one itself, and it calls vt+0x44 (0x4b8c2fd3, "message over"), which puts back the lock saved by vt+0x40
("message shown", 0x4b8c2f9e: save E+0x7c at +0x658, then lock). The Randomizer never showed a message, so its
saved byte is 0, and E+0x7c becomes 0 for every preset. A locked preset chosen afterwards keeps its lock. The
forced fade to its palette runs either way; what is lost is the lock against the auto countdown.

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
- A stock preset finds its movement by class name (0x4b8c05f9), so it gets the first `CLinearShift`; the second
  is only ever picked by Randomization.

Render (0x4b8c36c1) runs the timers, calls the object at +0x61c (vt+0x18) if there is one, then frame. After
that comes the optional help or info text.

Frame (0x4b8c482c), in this order:

1. The pre effects: vt+0x10(levels, engine). An effect is skipped when `effect.flags & movement.flags` is
   non-zero (flags are at +0xa8).
2. The holder applies the movement (0x4b8c016f).
3. The post effects.
4. The fade object blurs the picture (0x4b8bfd46).

## Randomization (preset 0)

The built-in preset (0x4b8bf94b; the base ctor is 0x4b8c49a6, vtable 0x4b605460) re-randomizes itself on two
timers. Its handlers differ from the stock presets' in four slots:

| slot | address | what |
|---|---|---|
| +0xc activate | 0x4b8c2eb4 | timers (+0x64c, +0x650) and the stored size (+0x640, +0x644) to 0; fade `tbl(0, 255, 1)`, `ring(1)` |
| +0x10 deactivate | 0x4b8c31ca | (timers on) holder to 0, release the current (+0x618) and next (+0x61c) movement |
| +0x14 size | 0x4b8c2ef3 | +0x640 = w, +0x644 = h; restore the saved palette lock (0x4b8c2fd3); unpause |
| +0x34 movement timer | 0x4b8c2f36 | `+0x650 = rand() % 390 + max(60, h644 / 3)`, then new movement |
| +0x38 effects timer | 0x4b8c2f75 | `+0x64c = rand() % 310 + 90`, then new effects |

The size message comes only when the surfaces are created. So the movement timer's minimum is 96 frames
(288 / 3) when Battery starts in Randomization, but **60 after any later switch to it**, because activate cleared
the stored height. Activate leaves E+0x7c alone, so a palette lock set by the last stock preset stays on.

Render (0x4b8c36c1), unless paused (+0x655, +0x657):

1. Both timers count down. A timer below 1 runs its handler: the movement timer first.
2. If there is a next movement, build 3 more rows of it (vt+0x18).
3. Frame (0x4b8c482c), as for the stock presets.

**New movement (0x4b8c3d69):**

1. If there is a current movement: resize it to 0×0 (which frees its map and transitions) and release it.
2. The next movement becomes current, and the holder (0x4b8c0136) gets it.
3. Pick `list[rand() % 15]` again while it is the current one. The outgoing movement may be picked again.
4. Resize the pick to E's size with E+0x3a (transitions) and call vt+0 (randomize, then "parameters
   changed").
5. With no current movement (the first time), go round again. Otherwise the pick's previous movement (+0x128,
   0x4b8bff85) becomes the current one.

**New effects (0x4b8c3e71):**

1. Clear the pre (+0x620) and post (+0x630) lists.
2. `n = rand() % 2` pre effects. Each try takes `list[rand() % 10]` and keeps it only if its flags have bit 0
   (the edge effects). A rejected try still costs its `rand()`.
3. `n = (rand() % 4 + 1) / 4 + 1` effects with flags bit 1, each put post when `rand() % 2 == 0`, else pre.
   (When the current movement's +0xac has bit 0, `rand() % 6 != 0` decides instead. Nothing sets +0xac.)
4. Each effect is randomized (vt+0) as it is taken. The same effect can be taken twice.

**Transitions.** E+0x3a comes from `PlayerTransitions`, which WMP turns on with 500 MB of RAM or more: on
under the harness on any current host; off on a real XP with 192 MB, which then gives different Randomization
frames (checked in a VM at both sizes; the port follows `Battery::set_memory`). Resize with it allocates 18 zeroed transition maps and sets step +0x10c = 0. As the next
movement's rows are built, 0x4b8bf515 fills them from the previous movement's map: with
`old = prev.map[i]`, `oy = old / w`, `ox = old % w` (unsigned), `dy = sy − oy` and `dx = sx − ox`, map k (1..18)
gets `ftol(f·dx) + (ftol(f·dy) + oy)·w + ox` with `f = k · 0.05263157894736842`. When the movement becomes
current, get-map (0x4b8bf4b3) returns `trans[step]` and counts the hold (+0x110) down; when the hold was
already below 1, the step advances and the hold becomes `rand() % 15 + 1`. At step 18 the transition maps are
freed and the map itself is used. The hold starts at 15 (ctor) and otherwise carries over from the last
transition.

The plumbing that decides whether a transition happens (all on the shared movement objects):

- Resize returns at once when the size is unchanged and there is a map. A movement that still has a map (from a
  stock preset, or from before Randomization was last deactivated) therefore **keeps step 18 and gets no
  transition**.
- Build rows (0x4b8bf605) drops the previous movement and the transitions when the previous movement has no
  map or a different size.
- Prepare resizes the previous movement to 0×0 every frame. If the outgoing movement was picked again as the
  next one, the new current movement frees it every frame: it is never built ahead and arrives with no
  transition.
- When the timer runs out before the next movement's map is complete (possible only with the 60-frame
  minimum), Prepare builds the rest at once and drops the transition.
- A stock preset that takes over a movement frees its transitions in Prepare (its map is not built), and frees
  the map of the movement Randomization was moving away from.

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
  off-surface coordinate is replaced as +0x11c says. Then `map[y·w + x] = sy·w + sx` (0x4b8bf515), which
  also fills the transition maps while a transition is pending (see "Randomization").
- **Transitions happen only in Randomization.** A **stock preset switch never transitions**: load
  (0x4b8c43ae) makes the new movement current at once, and Prepare builds its whole map on the next frame.
- **The port's map cache** (not in the original): a full build at 384×288 costs 30–60 ms of x87 emulation, so a
  switch would stall. Every movement's displacement except Swirl's final jitter is deterministic, so the port
  caches each pixel's base source position by class, parameters and size (`MapCache`). A cached build only
  applies the jitter (with the same `rand()` calls) and the bounds check. `idle` builds the base maps of the
  presets near the current one ahead of time, 6 rows a call. Only stock parameters are cached; Randomization
  builds its maps three rows a frame anyway.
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

Ctors clear +0x11c (off-surface → 0) for `CZoomShift`, `CRingSpinShift`, `CStretchShift`, `CEdgeFalloffShift`
and `CTrigStretchShift`; the others keep the pixel's own coordinate. `CTileShift` has flags 1, so pre effects
with flags 1 (the edge effects) are skipped under it. All intermediates are doubles (53-bit precision control,
so plain `f64` arithmetic); `q` is `r / (w >> 1)` and `D` is half the diagonal, `sqrt(w² + h²) · 0.5`.

| class | displace | what |
|---|---|---|
| `CLinearShift` | 0x4b8c5a6e | `(x + ftol(dbl1), y + ftol(dbl2))` |
| `CThingusShift` | 0x4b8c5b56 | `d = ((w>>2) − r) / ((w>>1) + (w>>2))`; `r' = w·dbl2·d + r`, `θ' = d·dbl1 + θ` |
| `CZoomShift` | 0x4b8c5c9c | D (0 → 1e-4); `θ' = θ + dbl1`, `r' = r − r/D · (w·dbl2)` |
| `CTrigShift` | 0x4b8c6231 | D (0 → 1e-4); `g = fcos θ` (dbl3 = 0), `fsin θ` (1), by x's parity (2: even cos), else 0, times 0.6369426751592356; `θ' = θ + dbl1`, `r' = r − r/D · (w·dbl2) · g` |
| `CSinShimmerShift` | 0x4b8c63f3 | dbl3 = 0: `y' = ftol(y − (fsin(x·dbl2) + fsin(y·dbl2))·dbl1)` (the sum of two unrounded sines rounded once), 1: the same for x; else unchanged |
| `CEdgeFalloffShift` | 0x4b8c6502 | `k = dbl1 + 1`; dbl2 = 0: `x' = ftol(k·x)`, 1: `y' = ftol(k·y)`, 2: `t = w − 1 − x`, `x' = x − ftol(k·t − t)`, 3: the same for y with h; else unchanged |
| `CTrigStretchShift` | 0x4b8c6d74 | `(θ1, r1)` as `CTrigShift` but with no zero guard for D; `(θ2, r2) = polar`, `q = r2/(w>>1)`, `n = ftol(h·dbl4)`, `r3 = r2 − n·q·q·q`; `r' = (r1 + r1 + r3)·⅓`, `θ' = (θ1 + θ1 + (q·dbl1 + θ2))·⅓` (⅓ = 0.3333333333333333) |
| `CStretchShift` | 0x4b8c5f86 | `n = ftol(h·dbl2)`, `q = w < 2 ? 0 : r/(w>>1)`; `r' = r − n·q·q·q`, `θ' = q·dbl1 + θ` |
| `CTileShift` | 0x4b8c60b1 | `t = h·dbl1` (0 → 1e-4), `inv = 1/t`; per axis (y first) `f = c − ftol(inv·c)·t`, `v = inv·f`, `c' = c − ftol(v·v·v·f)` |
| `CStarburstShift` | 0x4b8c667d | `n = ftol(h·dbl2)`. dbl4 == 0: `q = fsin(ftol(dbl3)·θ)·q`, `r' = n·q³ + r`. Else (dbl3 == 0 is stored as 1): `ftol(θ / (6.28/dbl3))` odd → `r' = n·q³ + r`, even → `r − n·q³`. `θ' = q·dbl1 + θ` |
| `CSwirlShift` | 0x4b8c683d | `x += ftol(fsin(dbl3·6.28/h·y)·dbl2)`, `y += ftol(fcos(dbl3·6.28/w·x)·dbl2)` (the original x, y); polar of that; `θ' = θ + dbl1`, `r' = r − fsin(θ'·dbl3)·dbl2`; cartesian; then `d = rand() % 4 − 2` is added to y and x, negated for the original y < cy and x < cx respectively. **`rand()` once per pixel.** |
| `CTwirlocity` | 0x4b8c69f0 | `s = h·0.5f`; `v = dbl3 == 0 ? (s ≠ 0 ? r/s : 0) : (r ≠ 0 ? s/r : 0)`; `θ' = fcos(v·π·dbl1)·dbl2 + θ` |
| `CShiitake` | 0x4b8c6bf9 | `r' = r + dbl1`; `u = cy ≠ 0 ? 2π·r'/cy : r'` (2π as f32); `θ' = fcos(u·dbl4)·dbl2 + θ + u·dbl3` |

Randomize (vt+0xc), in `rand()` order. `k` is a fresh `rand() · 3.051851e-05f`; constants written `0.1f` are f32
widened to double, the others doubles; everything is computed in doubles and stored as a double.

| class | randomize | parameters |
|---|---|---|
| `CLinearShift` | 0x4b8c5a2d | `dbl1 = rand % 6 − 3`, `dbl2 = rand % 6 − 3` |
| `CThingusShift` | 0x4b8c5b09 | `k·0.8f − 0.4f`, `k·0.2f` |
| `CZoomShift` | 0x4b8c5c49 | `k·0.1f − 0.05f`, `k·0.2 − 0.1f` |
| `CRingSpinShift` | 0x4b8c5dc1 | `k·0.1f − 0.05f`, `k·0.8` |
| `CStretchShift` | 0x4b8c5f39 | `k·0.1f − 0.05f`, `k·0.3` |
| `CTileShift` | 0x4b8c6085 | `k·0.2` |
| `CTrigShift` | 0x4b8c61cd | `k·0.1f − 0.05f`, `k·0.1 − 0.05f`, `rand % 3` |
| `CSinShimmerShift` | 0x4b8c6399 | `k·10 − 5`, `k + k` (one k), `rand % 2` |
| `CEdgeFalloffShift` | 0x4b8c64c1 | `k·0.1f`, `rand % 4` |
| `CStarburstShift` | 0x4b8c6601 | `k·0.1f − 0.05f`, `k·0.3`, `m + m % 2` with `m = rand % 40`, `rand % 2` |
| `CSwirlShift` | 0x4b8c67d1 | `k·0.1f − 0.05f`, `rand % 20 − 10`, `rand % 24 − 12` |
| `CTrigStretchShift` | 0x4b8c6cf9 | `k·0.1f − 0.05f`, `k·0.1 − 0.05f`, `rand % 3`, `k·0.3` |
| `CTwirlocity` | 0x4b8c699d | `rand % 50 + 1`, `k·0.6f`, `rand % 10` |
| `CShiitake` | 0x4b8c6afd | `k·11 − 1`; `rand % 100 == 0 ? k·50.265484f : k·0.15707964f`; `rand % 100 == 0 ? k·8 : k·0.05f`; `t = rand % 10`: 0 → `rand % 100 + 1`, < 4 → `rand % 5 + 1`, else `rand % 2 + 1` |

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
| `CJiggyScribble` | 2 | 0x4b8c8211 | below |
| `CJDar` | 2 | 0x4b8c7b5d | below |
| `CGalaxy` | 2 | 0x4b8c84a5 | below |

Randomize (vt+0xc; vt+8 does nothing for effects), in `rand()` order, `k` as for the movements:

| class | randomize | parameters |
|---|---|---|
| `CEdgeTrace` | 0x4b8c6ecd | `rand % 30 + 35` |
| `CEdgeGradiant` | 0x4b5b8eb9 | nothing |
| `CCosEdgeGradiant` | 0x4b8c7240 | `k·0.09f` |
| `CWaveEdge` | 0x4b8c7325 | `rand % 2` |
| `CSpectrumEdge` | 0x4b8c7411 | `rand % 10`, `rand % 10 · 2 + 2`, `rand % 11 + 4` |
| `CCircleWaveform` | 0x4b8c75fd | `a = rand % 5`, `b = rand % 5`; `dbl1 = rand % 4`, `dbl2 = (a == 0 ? 2 : 1) + (b == 0)`, `dbl3 = k·0.6f + 0.05f` |
| `CDotPlane` | 0x4b8c4f9a | see `CDotPlane` |
| `CJDar` | 0x4b8c7a48 | `rand % 100 + 5`, `rand % 4`, `rand % 2`, `pow(2, rand % 4 + 2)`, `k·1.5f + 0.3f`, `rand % 2`, `rand % 95 + 5`; colour `rand % 256`; bouncer y = `rand % 200`, x = `rand % 200`, vy = `f32(k)`, vx = `f32(k)` |
| `CGalaxy` | 0x4b8c7ea9 | see `CGalaxy` |
| `CJiggyScribble` | 0x4b8c8164 | `rand % 100 + 4`, `rand % 200 + 40`, `rand % 1000 + 300`, `rand % 20 + 1`, `k·0.6f + 0.05f`, `rand % 10`, `rand % 10` |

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

### CJiggyScribble (ctor 0x4b8c8af9, vtable 0x4b5b7ddc)

+0xb8 rotation (double, 0). An epicycle in `ftol(dbl3)` points:

- `lines = dbl7 == 9`; `step = dbl3 ≠ 0 ? 2π_f / dbl3 : 0` (2π_f is 2π as an f32, 6.2831854820251465).
- `s = f1[5] + f1[3] + f1[1] + f0[4] + f0[2] + f0[0]`; `amp = s · 0.00065359477124183 · (dbl2 − dbl1)`
  (1/1530: six bytes).
- `v = dbl5 + rot`; `rot = v > 2π_f ? v − 2π_f : v`.
- Point(t), with `u = t·dbl4`:
  - `a = fcos(u)·dbl1 + fcos(t)·amp` and `b = fsin(u)·dbl1 + fsin(t)·amp`;
  - `r = sqrt(b·b + a·a)` and `θ = fpatan(st1 = a, st0 = b) + rot`. That is the angle of (b, a): x and y are
    swapped;
  - `(fcos θ · r + w/2, fsin θ · r + h/2)`.
- t runs from 0 by `t = step + t`. Dots: if the point lies in the surface (as doubles), A[ftol(Y)·w + ftol(X)] =
  0xff. Lines: clamped lines from point(0), then from each point to the next, in 0xff.

### CJDar (ctor 0x4b8c8969, vtable 0x4b5b7dac, randomize 0x4b8c7a48)

Fields: +0xb0 colour (byte), +0xb8 angle (double), +0xc0 a bouncer, +0xf8 ray count, +0xfc toggle.

The ctor runs inside the engine's ctor, **before FinalConstruct's `srand`**, so it draws from a fresh thread's
generator (state 1) in the harness, and the effects are constructed in the order of the engine list (`CJDar`
and then `CGalaxy` are the only ones that call `rand`):

1. colour = rand % 256;
2. angle = `rand · 3.051851e-05f · π_f` (stored as a double);
3. y = rand % 200, then x = rand % 200 (the bouncer's position, as ints and f32);
4. vy = `f32(rand · 3.051851e-05f)`, then vx the same.

dbl2 = 1 and dbl7 = 100.

The bouncer (0x4b8c792d, also in `CGalaxy`) keeps x, y (ints at +0, +4), a box of 0..512 × 0..352 (fixed,
whatever the surface size), a size of 40×40, the velocity (f32, +0x28/+0x2c) and the position (f32,
+0x30/+0x34). Step (0x4b8c799f, k = 6.0f):

- `fx = f32(k·vx + fx)`, and x = ftol of the **unrounded** sum; `fy = f32(k·vy + fy)`, y = ftol(fy).
- vx flips if `x + 40 ≥ 512 && vx > 0` or `x ≤ 0 && vx < 0`; vy likewise with 352.

Render, only if dbl4 ≠ 0:

- n = ftol(dbl4) (+0xf8); step the bouncer.
- `bass = (f1[0] + f0[1] + f0[0]) · f32(1/9000)`; `k = ftol(−6.0 · bass)`; `angle = bass + angle`;
  `colour = (colour − k) % 256`; angle −= 2π_f if above it.
- `len = rand() % (w >> 1)`; `sum = Σ_{j < 512} f0[2j] + f1[2j + 1]`; `per = 1024 / n`. Nothing more unless
  sum, per and n are all non-zero.
- For each ray i < n, starting at the centre:
  - `part` sums pairs walking down from offset 0x7ff − i·per of the 2048-byte spectrum (the channels laid end to
    end): `bin[q − 0x3ff] + bin[q]`, `(per − 2)/2 + 1` times (none if per ≤ 1), as doubles;
  - `acc += ftol(part)`; `radius = acc · len / sum`;
  - `off = (1/(per·255)) · part · dbl5`, negated by `ftol(dbl2)`: 0 for even i, 1 when the toggle (flipped
    every ray, kept across frames) is 0, else when `rand % 2 == 1`;
  - `θ = off + angle`; `(x, y) = (ftol(fcos θ · radius) + w/2, ftol(fsin θ · radius) + h/2)`;
  - an arc from the previous point to (x, y) around the bouncer: 100 steps, the colour from +0xb0 to 0xff, mode
    3, lines when dbl6 == 0. If dbl3 == 0, also the same arc mirrored through the centre (`w − …`, `h − …`).

The arc (0x4b8c2c43, `x0` in `edx`, then y0, x1, y1, px, py, n, c0, c1, lines, mode):

- Nothing when n = 0. `r0`, `r1` are the integer distances from the pivot, square-rooted; `dr = r1 − r0`.
- The angles are `fpatan(dy, dx)`, or 0 when dx = 0, plus 2π_f if negative. **They stay in registers**: a0 is
  used unrounded until the first step adds to it.
- `d = a1 − a0`. Mode 1 always goes the other way round (`d − 2π_f`), 2 never, 4 when d < π_f, and others
  (3) when d ≥ π_f.
- For k < n: `rad = fsin(t)·dr + r0`, the point is `(ftol(fcos a · rad + px), ftol(fsin a · rad + py))`, in
  colour `ftol(c)`, as a dot (if inside) or a clamped line from the previous point (from (x0, y0) at first).
  Then `t += π_f/(2n)`, `a += d/n`, `c += (c1 − c0)/n`.

A pivot far off-screen makes the first point land exactly on an integer, so whether it truncates one pixel
lower depends on the 64-bit `fpatan`/`fcos` results. The port's x87 emulation rounds them to 64 bits for
this reason.

### CGalaxy (ctor 0x4b8c8a4d, vtable 0x4b5b7dc4)

Used only by Randomization. Fields: +0xb0 rotation (double, 0) and +0xb8 a bouncer (as `CJDar`'s). The ctor
places the bouncer at (0, 0) and draws vy, then vx = `f32(k · 5.6f)` from the unseeded generator (after
`CJDar`'s seven numbers).

Randomize (0x4b8c7ea9): `dbl1 = rand % 5 + 1`; `t = rand % 4`: 0 → `dbl2 = rand % 100 + 9`, 1..3 →
`rand % 20 + 10`; `dbl3 = (k·0.4f + 0.05f) / dbl1` (0.10000000149011612 if dbl1 were 0); `dbl4 = rand % 56 +
200`; `dbl5 = rand % 10`; `dbl6 = rand % 150`; `dbl7 = k · 6e-7f`; `dbl8 = k · 0.3f`; the bouncer at
(`rand % 200`, `rand % 200`, y drawn first) if dbl6 < 3, else at (0, 0); then vy, vx = `f32(k · 5.6f)`. dbl2 is
never read.

Render (0x4b8c84a5), with `s(i) = f0[i] + f0[i+2] + f0[i+4] + f1[i+1] + f1[i+3] + f1[i+5]` and 1/1530 =
0.00065359477124183:

1. If dbl6 < 2, the bouncer is steered:
   - `r² = fx² + fy²`; `ax = −fx·r²·dbl7 − vx·dbl8`, `ay = −fy·r²·dbl7 − vy·dbl8` (spring and damping);
   - `len = sqrt(vy² + vx²)`; the unit normal `(vy/len, −vx/len)` (0 when len is 0) times `s(0)/1530` is added;
   - the box becomes −w..w × −h..h; `vx = f32(f32(ux·s + ax) + vx)`, the same for vy (0x4b8c797f);
   - step the bouncer with k = 0.6f.
2. `rot += s(0)/1530 · dbl3`, minus 2π_f when above it.
3. `n = ftol(dbl1)`, `step = π_f / n` (0.5 if n ≤ 0). For i < min(n, 50): `r = s(i)/1530 · (h + dbl6)`, an arm
   (0x4b8c802d) at angle `i·step + rot` with `rw = wave1[i]/255 · r` and `wl = wave0[i]/255`.

An arm: the centre is `(w/2 + bx, h/2 + by)`. `x1 = ftol(fcos a · r)` and `y1 = ftol(fsin a · r)` (unrounded
sine and cosine), `q = 1 − wl`, `x2 = ftol(y1·q) + ftol(fcos a · rw)` (the unrounded cosine),
`y2 = ftol(f64(fsin a) · rw) − ftol(x1·q)`. Two arcs (see the arc below), mode 0, `n = ftol(dbl4)` steps,
colours 0xff to `ftol(dbl4)`, lines when dbl5 = 0: from the centre to centre + (x1, y1) around centre + (x2,
y2), and the same mirrored through the centre.

## CDotPlane (0xc690 bytes, ctor 0x4b8c585d, vtable 0x4b5b8b84)

This is Particle's grid (see `wmp-particle.md`) as an effect. The camera at +0xd4 is the same object (0x4b8c8c98
and 0x4b8c8d68), and so are the matrix product 0x4b8c4b86, the point transform 0x4b8c4e09 and the rotations.

Parameters:

- dbl1 is the grid size n (the points array is 50×50 with a row stride of 50).
- dbl2's bits 0, 1 and 2 turn on rotation about x, y and z.
- dbl4 is overwritten on a size change.

The flags are 2. Randomize (0x4b8c4f9a): the reset 0x4b8c4eb0 (rotation counters and angles to 0, the three
rotations and the translation to identity, gravity 0.01, speed 0, dirty), the stored size to 0 (so the camera is
set up again), `dbl1 = rand() % 28 + 20`, and dbl2 gets bits 2, 1 and 0 in turn, each when `rand() % 4 == 0`.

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

Every other stock preset (2–25, `bat-pN`: sa-mix, 360 frames each) is identical as well. So are these:

- 1500 synthetic frames of presets 3, 5, 7, 9, 13, 15, 18, 22 and 25 (`bat-long-pN`);
- random spectra with seed 4242 for presets 6, 10, 20 and 21 (`bat-rand-pN`).

Randomization (`--preset 0`; with `--switch F:P,..` the harness also calls `SetCurrentPreset(P)` before frame
F). All identical:

- `bat-p0`: sa-mix, 360 frames.
- `bat-p0-syn` (3000 synthetic frames, seed 777), `bat-p0-mix` (sa-mix repeated, 3600 frames, seed 4321) and
  `bat-p0-rnd` (random spectra, 3000 frames, seed 4242): together every movement but `CTrigStretchShift`, every
  effect, and dozens of transitions.
- `bat-p0-s1003`, `bat-p0-s1004`: synthetic, seeds 1003 and 1004; 1003 starts with `CTrigStretchShift`.
- `bat-switch1`: Randomization ↔ presets 22, 13 and 1 (2400 frames). Preset 22 shares `CStretchShift` with the
  movement Randomization had queued, and its palette lock carries over.
- `bat-switch-s3000`, `bat-switch-s3038`: switches to presets 7 and 3 and back, with movement timers below 96
  after reactivation (down to 60), so the next movement arrives unfinished.

Other resolutions (`--resolution F:R,..`; captures `--size` match the resolution). All identical:

- `bat-r0-p0`, `bat-r2-p0`: Randomization at 256×192 and 512×384, sa-mix repeated, 2400 frames.
- `bat-r0-stock`, `bat-r2-stock`: every stock preset in turn (60 frames each) at both sizes.
- `bat-rchange`: eight resolution changes at 384×288 around switches to presets 9 and 16 and back
  (2000 frames). The 420 frames rendered at another size are stretched by the original and not compared;
  every later frame at 384×288 matches.

Not covered yet: the help and info text.

`PlayerTransitions` depends on the machine's RAM; the harness (and the port) run with transitions on.
