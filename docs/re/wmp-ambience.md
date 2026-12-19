# Ambience (wmp.dll)

Ported as `wmpvis_core::wmp::Ambience` (`crates/wmpvis-core/src/wmp/ambience/`). It is pixel-exact against the
original under the harness at its 256×192 internal resolution (see "Verification"). Offsets are from the
**object** unless noted. `IWMPEffects` sits at +0x698 (Render's `this`, vtable 0x4b724594). The registry and
strings call it "Assault".

## Creation

Object map creator 0x4b63aa69. Ctor 0x4b63a6e0:

- Preset +0x6a8 = 0 and channel count +0x6ac = 0, so mono until `MediaInfo` says 2.
- Two surface objects (vtable 0x4b7249a0) at +0x6c0 and +0x758, referenced through +0xc64 (A, the picture) and
  +0xc68 (B, scratch).
- Stop counter +0x7f0 = 300.
- Palette fade state: t = dt = 0, not fading, countdown +0x834 = 200, set +0x838 = 0, current/from entry
  (+0x820/+0x824) = table entry 0.
- Beat peaks +0x127c/+0x127d = 0xff.
- Random: counter +0x13c4 = 0, length +0x13c8 = 0, preset +0x13cc = 1.
- `Assault_Resolution` from the registry → +0x6a4. The default is 0. The resolution table at 0x4b9b2e40 is
  256×192, 384×288, 512×384.
- BITMAPINFO at +0x83c is zeroed, so palette indices 0 and 255 stay black. Then:
  - geometry (0x4b63995b: w, h, cx = w/2, cy = h/2 at +0xc6c..+0xc78);
  - palette from table entry 0;
  - `tbl(1, 0xfe, 1)`;
  - `ring(false)`;
  - the 80-entry bass history +0x1284 zeroed.
- `tbl[0]` and `tbl[255]` (+0x117c, +0x127b) are **never written**. Under the harness they hold 0x2f. In practice
  they are never read either: no pixel is ever 0 or 255 once the surfaces exist.

The surfaces are 8 bpp bottom-up DIB sections. The pitch is the width rounded up to 4, which equals the width at
every offered resolution. When they are created (property setter 0x4b63b198 and the first-render path) both are
**filled with index 1**, and the current preset is initialised again (0x4b639736).

`SetCurrentPreset` (0x4b63a554) accepts 0..=13: it stores the preset and runs its init.

## Render (0x4b724a07)

By `TimedLevel.state`:

- **Playing:**
  - If fading, `pal_step`.
  - Stop counter = 300.
  - Run the preset's render function (`ecx` = object, `edx` = levels).
- **Stopped:**
  - Counter −= 1.
  - While it stays > 0: blur A→B, swap, draw the four edges in colour 1, present.
  - Afterwards: FillRect the rectangle with palette colour 1, with no blit.
- **Paused (and anything else):** present only.

Present: `SetStretchBltMode(COLORONCOLOR)` + StretchDIBits of A. Timing logic chooses between that and 0x4b72104f
for window DCs; the harness's memory DC takes the plain path.

Waveform channel 0 is levels+0x800. Channel 1 is levels+0xc00 only when +0x6ac == 2, otherwise channel 0 again.
The spectrum is read from channel 0 only.

## Palette

Table 0x4b9b1748 has 26 entries of four COLORREFs `c0 c1 c2 c3`. Entries 0..12 are the dark set (base 0) and
13..25 the bright set (base 13). The values are in `PALETTES` in the source.

- **build (0x4b7211ae):** for i in 0..127, index 1+i = `c0 + trunc(i · (c1−c0) · float(1/127))` per byte
  (u8 wrap), and index 128+i the same from c2 to c3.
- **pal_start(entry, frames) (0x4b72131d):**
  - from = the blended colours (+0x800, copied to +0x810) if a fade is running, else the current entry.
  - t = 0, to = entry, fading.
  - dt = `float(1/frames)`.
- **pal_step (0x4b72390c):**
  - `t = float(dt + t)`.
  - If the unrounded sum < 1: blend each of the four colours with 0x4b723888 (`a + trunc((b−a)·t)` per byte),
    then build from the blend.
  - Else: t = 1, stop fading, build from `to`.
- **pal_choose(n=13, base) (0x4b722e8c):** every preset calls it first.
  - If base equals +0x838: return while fading, or while `--countdown > 0`.
  - Otherwise:
    - countdown = `rand()%500+100`;
    - frames = `rand()%800+200` if the set is unchanged, else 200;
    - entry = `rand()%13+base`;
    - `pal_start`; +0x838 = base.

## Tables

- **tbl_set(lo, hi, dec) (0x4b639a4f):** `tbl[i] = max(1, i−dec)` for i in lo..=hi.
- **ring(flag) (0x4b6399f9):** `ring[s] = flag ? tbl[s/5] : s/5` for s < 0x500, with 0 → 1 and 255 → 254.
- **blur(src, dst) (0x4b720df9):** `dst = ring[sum of the 5-point cross]` for the interior only. The dst border
  keeps whatever it held, so after "swap" A's border is the older frame's.
- **warp(src, dst, map) (0x4b7231bf):** `dst[i] = src[map[i]]`. `map[w·y+x]` holds a byte offset into src.
- **border_lut(S, lut) (0x4b7232f5):** row 0, the first and last pixel of rows 1..h−2, and row h−1 go through `lut`.

## Detectors

- **beat (0x4b722ebe):**
  - Peaks p, q decay by 1 while above 200 and 170.
  - Then p = max(p, freq[1]) and q = max(q, freq[2]).
  - If both maxima are the new values (`>=`), add 10 to both (u8, **wraps**) and report a beat.
- **loud (0x4b8b90c4):**
  - sum = freq[1..=16]; true if the sum beats more than 60 of the 80 history entries.
  - The history slot +0x1280 is then overwritten.

Both run every frame in the presets that use them. They have no `rand()`, so their order does not matter.

## Shapes

All coordinates are memory coordinates (row 0 at the bottom). `line` (0x4b720e69) is a Bresenham line without
clipping: y-major when dx ≤ dy, the error steps when it exceeds the major axis, and both ends are drawn.
`cline` (0x4b722f65) clamps all four coordinates first.

- **scope(y, x0, x1, amp, c, wave) (0x4b7237d2):**
  - ampf = `float(amp/256)`, base = y − amp/2, the first point from `wave[0]`.
  - w ≤ 256: x steps by 1 from x0+1 below x1.
    - `acc = float(acc + float(256/(x1−x0)/256))`, using the unrounded sum for `wave[trunc(256·sum)]`.
    - Each point is `trunc(wave·ampf) + base`, joined to the previous one with `line`.
  - w > 256: i in 1..256, x = `trunc(i/256 · float(x1−x0)) + x0`.
- **polar(amp, base, cbase, ctop, spokes) (0x4b8b9d62):**
  - For i in 1..256: θ = `i/256 · float(3.14159)`, frac = wave/256.
  - colour = `cbase + trunc(float(ctop−cbase+1) · frac)`, radius = `trunc(float(amp−base)·frac) + base`.
  - Channel 0 at `(cx + trunc(cos·r), cy + trunc(sin·r))`. Channel 1 mirrored: `cy − trunc(sin·r)`, using the
    stored double sin rather than the 80-bit one.
  - Odd i are single pixels (unclipped), even i are `cline` spokes from the centre. `spokes` forces spokes.
- **curve(R, off, c0, c1) (0x4b722fda):** like polar.
  - Radius `trunc(float(R)·frac) + off`, colour `c0 + trunc((c1−c0)·frac)`.
  - Consecutive points are joined with `cline` (i ≥ 2).
  - Channel 0's frac is rounded to float; channel 1's is not.
- **drip(x0, y0, x1, y1, amp, c, wave) (0x4b8b9f5d):**
  - θ = `atan2(dy, dx) + 1.570795059204` (double); c, s = float cos and sin.
  - v_i = `trunc(wave_i · float(1/255) · amp) − amp/2`.
  - Point i = `(x0 + trunc(c·v) + trunc(dx·T), y0 + trunc(s·v) + trunc(dy·T))`, with T starting at
    `step = (L/256)/L` (L = half the length) and growing by it. Points are joined with `cline`.
- **fan(ang, len, cx, cy, amp, c, wave) (0x4b8ba8e5):** drip from `(cx, cy) + len/2·(cos, sin)(ang)` to the same
  at `ang + float(π)`.
- **sparks(q):** n = `trunc(w·h·q)` (re-evaluated every pass).
  - dx = `rand()%(w−2) − cx`, dy = `rand()%(h−2) − cy`.
  - x = `trunc(rand()%10 · 0.1 · dx) + cx`, then y the same.
  - Draws a plus in 0xb4 with a 0xfe centre.

## Warp maps

Built by each preset's init, for every pixel (x outer, y inner), from dxp = cx − x, dyp = cy − y, d = |(dxp, dyp)|
and θ = atan2(dyp, dxp). The polar maps sample `nx = w − trunc(cos θ'·r) − cx`, `ny = h − trunc(sin θ'·r) − cy`.
They use the identity when (nx, ny) is outside the surface or the map says so.

| builder | used by | θ', r |
|---|---|---|
| M1 0x4b8b914b (a, b) | Swirl | θ+a, d−b; identity if r ≤ 0 |
| M2 0x4b8b92a4 (a, b) | Warp, Anon, Windmill, X Marks, Drain | θ+a, d − b·(b<0 ? (R−d)/R : d/R), R = ½·|(w,h)|; identity if r ≤ 0 |
| M3 0x4b8b9450 (a, b) | Falloff | θ ± a·|dxp/cx| (minus when dxp and dyp differ in sign), r as M2, no r check |
| M4 0x4b6397d5 (a, b) | Water | θ+a. Subtract b from d while > b (≤ 201 times, m = what was taken), t = (b−rest)/b, r = max(d − t³·b, m) |
| M5 0x4b8b9601 (a) | Bubble | identity outside K = cy−10. θ+a, r = max(0, d − max(1, (d/K)³·K)) |
| M6 0x4b8b97a9 (a) | Dizzy | t = 1−|dxp|/cx (< 0.05 → 0.05), θ + a·t, r = d + (1−t)·d·t⁵ |
| M7 0x4b8b9925 (pb, pa) | Niagara | not polar: u = (cx−|cx−x|)/cx. Source (x ∓ trunc((1−u)·pa), y + trunc(u³·pb)), clamped |
| M8 0x4b8b9a39 (a, b, n) | Blender | r = d−b, k = trunc(r), m = k%n folded at n/2, θ ± (m/(n/2))²·a by the parity of k/n; identity if r ≤ 0 |
| M9 0x4b8b9bde (a, b) | Thingus | g = (w/4 − d)/(3w/4), r = b·g + d, θ + a·g; identity if r ≤ 0 |

## Presets

Init (0x4b639736 jump table) → render function. "Swap" exchanges A and B. Warp and blur always go A→B and then
swap. `frame(c)` is the four edge lines. Maps, constants and flags are reset by init.

| # | name | init | render |
|---|---|---|---|
| 0 | Random | `srand(time())`, counter = length+1 | 0x4b8bc799: counter+1; when ≥ length: counter = 0, new preset `rand()%13+1` ≠ old, length `rand()%1100+400`, its init. Then render it |
| 1 | Swirl | tbl(1,7f,4), tbl(80,fe,2), ring(1), M1(0.07, 1) | 0x4b8ba965: palette set 0; beat → fill fe + frame(7f); warp; polar(cx−cx/4, cx/4, 1, 7f); blur; border; scope(cy/2, …, cy/4, 7f, ch0) and at cy+cy/2 (ch1) |
| 2 | Warp | tbl(1,fe,1), ring(0), M2(−0.07, w·0.05) | 0x4b8bab15: r = cy/8; beat → curve(r, r−2/−4/−6, c8, fe); curve(r, r, 1, fe); warp; blur; 1 at the 4 centre pixels; border |
| 3 | Anon | tbl(1,fe,2), ring(1), M2(±0.04, w·0.05), flag | 0x4b8bacbc: polar(cy/2, 0, 1, fe); warp (flag ? −0.04 : +0.04); scope(cy, …, cy/2, fe); beat → scopes at cy±2, flag ^= 1; blur; border |
| 4 | Falloff | tbl(1,fe,2), ring(1), M3(−0.05, −w·0.01) | 0x4b8bae3c: warp; loud → scope(cy, amp cy); beat → scopes at cy±2; blur; lines fe on rows 0, h−1 and columns 0, 1, 2, w−1, w−2, w−3 |
| 5 | Water | tbl(1,fe,1), ring(1), M4(−0.005, h·0.1), flag | 0x4b7231fa: set flag ? 13 : 0; beat and not fading → with chance 1/(flag ? 4 : 2) toggle and fill fe; scope(cy, cy/4, flag ? fe : 7f); curve(cy−1, 0, 7f, 7f); warp; blur; border |
| 6 | Bubble | tbl(1,fe,2), ring(1), M5(0), flag | 0x4b8bb05f: set flag ? 13 : 0; beat and not fading → toggle with chance 1/(flag+1); curve(cy/2−cy/8, 0, fe, fe); curve(cy/8, 0, 1, 1); warp; blur; frame(1) |
| 7 | Dizzy | tbl(1,fe,8) copied to tbl2; tbl(1,fe,1), ring(1), M6(∓0.05), flag | 0x4b8bb1e5: beat → toggle, lines fe on rows 0 and h−1; border through tbl2; scopes at cy∓cy/2 (amp cy−2, ch0/ch1); polar(cy/4, 0, 1, fe); warp (flag ? −0.05 : +0.05); blur |
| 8 | Windmill | tbl(1,fe,3), ring(1), M2(−0.03, w·0.04), angle 0 | 0x4b8bb382: beat → (not fading and `rand()%8==0` → fill fe), sparks(0.001); fan(angle, w, cx, cy∓cy/4, cy/2, fe, ch0/ch1); angle += 0.005; warp; blur; frame(1) |
| 9 | Niagara | tbl(1,fe,5), ring(0), M7(trunc(h·0.025), trunc(h·0.06)), stage 0, flag | 0x4b8bb6af: stage 0 drops the falls in (e = pos−h for h frames), 1 narrows them, 2 holds them at w/16+2. Beat → 8 drip pairs, 1..10 random edge pixels, and in stage 2 random fill/edge lines/set toggle; border; loud → 3 drip pairs; warp; blur |
| 10 | Blender | tbl(1,fe,2), ring(1), M8(∓0.08, 1, trunc(h·0.1)), flag | 0x4b8bbace: beat → toggle; blur; warp (flag ? −0.08 : +0.08); scopes at cy−1, cy, cy+1 (amp cy/2, ch0) |
| 11 | X Marks the Spot | tbl(1,fe,2), ring(1), M2(±0.03, w·0.01), flag, angle π/4 | 0x4b8bbc0c: beat → 1/20 fill fe, 1/5 toggle, 1/5 sparks(0.004); blur; warp (flag ? −0.03 with angle += 0.01 : +0.03 with angle −= 0.01); loud → fans at angle and angle+π/2; frame(1) |
| 12 | Down the Drain | tbl(1,fe,ff) (all 1), ring(0), M2(0.02, −w·(w>500 ? 0.005 : 0.01)), angle 0, scale 0.75, flag | 0x4b8bbfa3: beat → (at ±0.75: 1/5 toggle), 1/10 grid += 20; scale ±0.01 towards ±0.75; blur; border; warp; two fans of length h at `(w,h) ∓ cy·scale·(cos, sin)(angle) − (cx, cy)`; border; grid of pluses every 25 px while the grid counter runs; angle += 0.01 |
| 13 | Thingus | tbl(1,fe,1), ring(1), angle π/4, M9(0.2, w/8) | 0x4b8bc324: beat → 1/15 fill fe, sparks(0.004); blur; warp; angle −= 0.03; loud → fans at angle and angle+π/2; frame(1) |

Every preset with a "flag ? 13 : 0" palette set passes the flag **before** toggling it. The others use set 13,
except Swirl, which uses set 0.

### The +0x220 variant

Every init and render tests the byte at +0x220. When it is set they pick a second map slot, other constants
(e.g. Swirl and Warp swap ±0.07, Water uses 0.005) and other Niagara counters. It is 0 under the harness and was
not traced further. The port implements only the 0 path. Most likely it is a DirectDraw-surface mode, and in it
the surfaces are filled with 1 through 0x4b8bc658.

## Verification

`harness/run.sh … --vis ambience --size 256x192` + `wmpvis-refdiff`. The x87 transcendentals use the
double-double `Ext` model (`crate::x87`). All of these are identical:

- Every preset (0..=13) over 360 frames of `sa-mix-1-B`.
- Random over 3000 synthetic frames (several switches and palette fades).
- Niagara, Drain and Water over 1500 synthetic frames.
- Mono (`--channels 1`, `sa-mono-B`) for Swirl and Thingus.
- X Marks the Spot on `random.raw`.
- Anon through play → stop (past the 300-frame fade into the fill) → play → pause → play.
