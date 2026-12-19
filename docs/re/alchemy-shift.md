# Alchemy: Shift (`CToleranceShift`)

Registry index 0, type 3 (`kind::SHIFT`), name string 0x67, timer id 9. Every frame the previous image is
remapped through a displacement table (`dst[i] = src[table[i]]`) and blurred. The tables come from one or two
**shift functions** (`CToleranceShiftEffect` subclasses). Port: `crates/wmpvis-core/src/alchemy/shift.rs`
and `shift_effects.rs`. Pixel-exact against the harness on the MMX/SSE path and the plain path (see the end of
this file).

All addresses are in `mpvis.dll` (base 0x4b0d0000). `ftol` is msvcrt `_ftol` (truncates); `RoundFloat`
(0x4b0dbfb3) rounds half away from zero, and its argument is a `double` stored to `float` first.

## CToleranceShift (0x380 bytes, ctor 0x4b0de853)

| offset | field |
|---|---|
| +0x48 | transition mode: 0 sine ease, 1 every *m* frames, 2 random (1 in *m* per frame) |
| +0x4c | transition parameter *m* (init 1) |
| +0x50 | `TArray<CToleranceShiftEffect*>` children (data +0x54, count +0x58) |
| +0x60 / +0x64 | current shift A / A2 |
| +0x68 / +0x6c | next shift B / B2 |
| +0x70, +0x8c | two `CToleranceShiftData` (0x1c bytes: +4 table, +8 incomplete, +0xc first row not built) |
| +0xa8 | 22 transition `CToleranceShiftData` |
| +0x310 / +0x314 | pointers to the current / next of the two tables |
| +0x318 | transitions allowed = `!rd+0x30` (always true, nothing sets `rd+0x30`) |
| +0x319 / +0x31c / +0x320 | in transition / transition index / transition counter |
| +0x324 | `rowOff[y] = W*y`, y in 0..=H |
| +0x328 | 22 `i16` tables `mt[k][p] = ftol((p − W) * ((k+1) * (double)(1/23 as float)))`, p in 0..2W |

`AddShiftEffect` (0x4b0db339) adds the children in this order: 4 × OScope, 2 × Linear, 2 × Stretch,
2 × Snafu. The OScope constructor calls `Randomize`, so it consumes `rand()` before Alchemy's `srand`.

### Methods

- **SizeChange** (0x4b0de5ba): `BuildMultiplicationTables`; `SetSize` on every child; allocate both tables
  (zeroed, progress 0, incomplete); free all 22 transition tables.
- **Randomize** (0x4b0ddd7d): only if not in a transition and the next table is complete: `ForceRandomize(0)`.
- **NormalRender** (0x4b0de565): if A is null, `ForceRandomize(0)`; `UpdateTables(rd)->PerformShift(rd)`.
  There is no `MMXRender` (`hasMMX` is false), the MMX choice is inside `PerformShift`.
- **UpdateTables** (0x4b0de476): allocate via SizeChange if the current table isn't. If the current table is
  complete (or A is null): if in a transition and `AdjustTransitionIndex()` succeeds, return
  `trans[idx]`. Otherwise, if B is set and the next table exists: allocate all 22 transition tables if needed
  (and allowed), then `BuildNextTable()`. If the current table is incomplete: `CompleteTable(cur, A, A2)`.
  Returns the current table.
- **AdjustTransitionIndex** (0x4b0ddddb):
  - mode 0: `c = counter++`; if `c > m*22` then idx = 22, else
    `idx = max(0, ftol(fsin(((c+1)/(m*22)) * 1.5707963705062866) * 22.0))`
  - mode 1: `if (SafeMod(counter++, m) == 0) idx++`
  - mode 2: `if (SafeMod(rand(), m) == 0) idx++`
  - then: if `idx < 22` and `trans[idx]` is allocated return true; otherwise leave the transition, false.
- **CompleteTable** (0x4b0ddeb2): for rows `progress..H`, every x: `(x', y') = A.FormShift(x, y)`. An
  out-of-range coordinate (`(unsigned)x' >= W`) becomes the original coordinate if the child's
  `+0x4a` is set, else the child's fallback (`+0x4c`/`+0x50`, always 0). With A2: apply A2 to `(x', y')`
  with the same rule (falling back to A's result), then `x' = (x + x2) >> 1`, `y' = (y + y2) >> 1`.
  `entry = rowOff[y'] + x'`. Ends with progress = H, complete.
- **BuildNextTable** (0x4b0ddff0): at most 3 rows per call into the next table, from B/B2 as above; marks
  it complete when progress reaches H. If the current table and all 22 transition tables exist, each pixel
  also gets the transition entries: with `c = cur[i]`, `cx = c % W`, `cy = c / W` (unsigned),
  `trans[k][i] = rowOff[mt[k][W − cy + ny] + cy] + mt[k][W − cx + nx] + cx`, i.e. the source
  pixel moves (k+1)/23 of the way from the current table's choice to the next table's.
- **ForceRandomize(arg)** (0x4b0de629, vtable +0x10):
  ```
  inTransition = 0
  if arg && A:                       // debug key 'm'/'M': re-randomize in place
      A.Randomize(); if A2: A2.Randomize()
      cur.incomplete = 1; cur.progress = 0; CompleteTable(cur, A, A2); return
  if B:                              // promote next to current
      inTransition = allow; idx = counter = 0
      if next.incomplete: inTransition = 0; CompleteTable(next, B, B2)
      mode = RandLongBiasLow(0, 2, 3)
      m = rand()%3 == 0 ? rand()%15 + 1 : rand()%5 + 10
      if inTransition && any of A, A2, B, B2 has +0x49: m = 1
      swap(cur, next); A.selected = A2.selected = 0; A = B; A2 = B2; B = B2 = null
  if !B:
      next.incomplete = 1; next.progress = 0
      B = SelectRandomShiftEffect()
      if rand()%5 == 0 && B:
          B2 = SelectRandomShiftEffect()
          if B2 && (!B.+0x48 || !B2.+0x48): B2.selected = 0; B2 = null
  if !A: A = SelectRandomShiftEffect(); cur.incomplete = 1; cur.progress = 0
  ```
- **SelectRandomShiftEffect** (0x4b0de41e): `tries = 100; do { c = children[RandLong(0, n−1)];
  if (tries < 1) break; tries--; } while (c.selected)`. If `c` is free: select it, `c.Randomize()`, return
  it; else null.

## CToleranceShiftData::PerformShift (0x4b0dd720)

Does nothing (not even the swap) if the table is null. With `rd.MMX && !rd+0x30` and a third surface it
runs the MMX code. The SSE variant differs only in `movntq`/prefetch and gives the same output (checked:
`--cpu sse` and `--cpu mmx` captures are byte-identical). Otherwise it calls `PerformNonMMXBlurShift`.

Blur, per byte: `(3 * ((l + u + d + r) >> 2) + c) >> 2`.

### MMX path
After `Swap`: `src` = back (the previous front), `F` = front (staging), `T` = third (output).
1. **Bug:** the first loop never advances its table pointer: for k in 0..2W, `F[k] = src[tbl[k & 1]]`.
2. `n = ((H − 2) * W) / 4 * 4`. For j in 0..n: `F[2W + j] = src[tbl[j]]` (the shifted image lands two
   rows down in staging), and `T[W + j] = blur(F[W+j−1], F[j], F[2W+j], F[W+j+1], F[W+j])`. All reads are of
   values already written.
3. Top row, x in 0..W: `T[x] = blur(x == 0 ? F[W−1] : F[x], F[(H−1)W + x], F[W + x], F[x + 1], F[x])`.
   For x ≥ 1 the "left" term is the centre pixel.
4. Bottom row, x in 0..W−1 (the last pixel of T is never written):
   `T[(H−1)W + x] = blur(x == 0 ? F[HW−1] : F[(H−1)W + x], F[(H−2)W + x], F[x], F[(H−1)W + x + 1], F[(H−1)W + x])`.
5. Rotate: front = T, back = F, third = src.

### PerformNonMMXBlurShift (0x4b0dd570)
`Swap`; `front[i] = back[tbl[i]]` for all pixels; `Swap` back. Rows 1..H−2 of the front get the blur of the
shifted image (only the 3 colour bytes are written). Then `DrawLine(0, 0, W−1, 0, 0)` and the same for row H−1:
the Bresenham line leaves out its end point, so x in 0..W−1 of both rows become black. No rotation.

## Shift functions (`CToleranceShiftEffect`, base ctor)

Fields: +0x48 combinable (1), +0x49 instant transition (0), +0x4a out-of-range keeps the coordinate (1),
+0x4c/+0x50 fallback (0), +0x54 index. Vtable: +0x20 SizeChange, +0x2c OnSetParams, +0x30 FormShift.

### CTShiftLinear (string 0x69 "Linear Shift", ctor 0x4b0df43c)
Defaults: sx = sy = 0.5, dx = dy = 1, scaled = 0, mode = 0, wave = 0, freq = 4; `+0x4a = 0`.
- Randomize (0x4b0deaaa): `do { dx = rand()%7 − 3; dy = rand()%7 − 3; } while (!dx && !dy)`;
  `scaled = rand()%3 != 0`; `sx = RandDouble(0, 0.1)`; `sy = RandDouble(0, 0.1)`; `mode = rand()%8`;
  `wave = rand()%3`; `freq = rand()%15 + 1`.
- FormShift (0x4b0deb4d): unscaled: `x += dx; y += dy`. Scaled, by mode (Ax: `x = ftol((sx+1)*x)`;
  Bx: `t = W−x−1; x −= ftol((sx+1)*t − t)`; Dy/Cy the same for y): 0 Ax, 1 Dy, 2 Bx, 3 Cy, 4 Ax+Dy,
  5 Bx+Cy, 6 Ax+Cy, 7 Bx+Dy. Then wave 1: `x += RoundFloat(fsin(y/H*freq*pi_f) * (3*dy))`; wave 2:
  `y += RoundFloat(fsin(x/W*freq*pi_f) * (3*dx))`, `pi_f = (double)3.1415927f`.

### CTShiftStretch (string 0x6a "Stretch Shift", ctor 0x4b0ded50)
Defaults: twist 0.01, falloff 0.1, customCentre 0, fx = fy = 0.5, ripple 0, n = 5, D = 100.
- Randomize (0x4b0deedf): `ripple = rand()%2 == 0`; `n = rand()%15 + 1`;
  `twist = RandDouble(∓(ripple ? 0.22 : 0.1))`; `falloff = RandDouble(0.05, 0.3)`;
  `customCentre = rand()%2 == 0`; `fx = RandDouble(0.05, 0.95)`; `fy = RandDouble(0.05, 0.95)`; OnSetParams.
- OnSetParams (0x4b0df091, also SizeChange): clamp fx, fy to [0.01, 0.99]; `cx = ftol(W*fx)`,
  `cy = ftol(H*fy)`, `K = ftol(H*falloff)`; D = largest distance from (cx, cy) to the 4 corners (W, H inclusive).
- FormShift (0x4b0defc0): centre = customCentre ? (cx, cy) : (W>>1, H>>1); `a = fpatan(dy, dx)`;
  `r = sqrt(dx² + dy²)`; `q = r/D`; `r2 = r − K*q*q*q`; `ang = a + (ripple ? fsin(n*q*pi) * twist : q*twist)`;
  `x = ftol(fcos(ang)*r2) + cx`, `y = ftol(fsin(ang)*r2) + cy`.

### CTShiftSnafu (string 0x72, ctor 0x4b0df2c7)
Defaults: step 1, size 1, vertical 0. Randomize (0x4b0df376): `size = rand()%40 + 1`;
`step = rand()%4 + 1`; `vertical = rand()%4 == 0`. FormShift (0x4b0df3b3): `my = SafeMod(y, 2s)`,
`mx = SafeMod(x, 2s)`. Vertical: `mx > s ? y += step : y −= step`. Else if `my > s`:
`(W − x < s && mx > my − s) ? y += step : x += step`. Else `(x < s && mx > my) ? y += step : x −= step`.

### CToleranceShiftOScope (string 0x6d "Shift O' Scope", 0x240 bytes, ctor 0x4b0df9cd)
Fields: fold +0x88, inner +0x8c, R +0x80 (50), N +0x84 (10), checker +0x90 (1), spin +0x68; its own Stretch
(+0x98), Linear (+0x138) and Snafu (+0x1c0); cx2/cy2 (+0x228/+0x22c, W>>1 / H>>1); circle box +0x230..+0x23c.
Flags: `+0x4a = 0`, `+0x49 = 1` (transitions are instant), `+0x48 = 0` (never combined).
- Randomize (0x4b0df619): `fold = rand()%5`; `inner = rand()%4`; inner 0/1/2 randomize Stretch/Linear/Snafu,
  inner 3: `spin = RandDouble(−0.2, 0.2)`. fold 3: `R = rand()%250 + 5`, `N = rand()%50 + 3`, update the
  circle box. fold 4: `checker = rand()%10 == 0 ? rand()%300 + 1 : 1`.
- SizeChange (0x4b0df5bc): cx2, cy2; SetSize on Linear, Stretch, Snafu (that order); circle box.
- DoInPlacePixel (0x4b0df1cb), by inner: 0/1/2 the child's FormShift; 3 spin: `dx = hx − x`, `dy = hy − y`,
  `a = fpatan(dy, dx) + spin`, `y = (H − hy) − ftol(fsin(a)*r)`, `x = (W − hx) − ftol(fcos(a)*r)`.
- FormShift (0x4b0df6ef), by fold:
  - 0 mirror: x > cx2 → `x = W − x`; y > cy2 → `y = H − y`; if neither, DoInPlace.
  - 1 diagonal folds (`W*y` vs `H*x` and `(W−x)*H`); see `OScope::form_shift`.
  - 2 radial fold: `seg = halfDiag * 0.5`; if `ftol(r) / ftol(seg) == 0` mirror as fold 0, else
    `r' = r − 2(r − seg)`, `x = ftol(fcos(a)*r') + hx`, `y = ftol(fsin(a)*r') + hy` (a stays extended).
  - 3 tiles outside a circle of radius R: `f = 2R/N`, `x = RoundFloat(SafeMod(x, N+2)*f) + cx2 − R` (same
    for y); inside the circle DoInPlace.
  - 4 checker: if `checker != 0` and `(x/checker)%2 || (y/checker)%2` unchanged, else DoInPlace.

## Verification

Harness: `--effects 0` keeps only Shift; `--paint 150` fills the three surfaces with a test pattern before
frames 1, 151, 301, … (Shift alone on a black screen stays black). `wmpvis-refdiff` mirrors both.
- `--cpu sse`: 4 seeds × 6000 frames plus seeds 5, 9, 14 × 3000 frames (these include combined A+A2
  shifts) are all identical.
- `--cpu nommx`: 600 frames (seed 12345) and 3000 frames (seed 5) are identical.
- Mutation checks (each must fail at least one capture): the loop-1 bug, the blur rounding, the combined
  average (x and y), 3 rows per frame, the transition interpolation, the instant transition, Stretch's falloff,
  OScope's mirror and fold constant all fail. Computing the transition sine or Stretch's sine in `f64` instead
  of x87 extended precision does **not** fail. The difference is real but rare; the port keeps the x87 model
  (`x87.rs`).

> **Note:** a harness bug (fixed with SuperStar) shifted the option defaults: runs that didn't pass `--fps` and
> `--seed` used fps 12345, so the synthetic audio hardly changed, and seed 0. Those without `--paint` also got the
> test pattern every 30 frames. The diffs were valid (refdiff reads the settings back from `meta.txt`), but the
> runs exercised little level- and beat-driven behaviour. The runs below were redone with the real defaults.

Redone at 30 fps, 3000 frames each: seeds 5 and 9 (`--cpu sse`) and seed 5 (`--cpu nommx`) are identical, and the
combined-average and rows-per-frame mutants still fail.
