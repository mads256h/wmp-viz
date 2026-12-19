# Alchemy: WonderWave (`CTRenderWonderWave`) and the waveform helpers

Registry index 3, type 4 (foreground), name string 0x6c, timer id 13, `0x150` bytes. One or two "waveforms"
through the centre that rotate with the music, in a colour that ping-pongs between two drifting random colours.
Shift then smears them. Port: `crates/wmpvis-core/src/alchemy/wonderwave.rs` and `wave.rs` (the helpers, shared
with the other foreground effects). Pixel-exact against the harness (see the end of this file).

**The waveforms are always straight lines.** `NormalRender` passes `ftol(+0x58) * height` as the amplitude, and
+0x58 is in 0.1..0.425, so the amplitude is always 0. The intent was clearly `ftol(+0x58 * height)`. See
`enhancements.md`.

## CTRenderWonderWave

| offset | field | ctor | Randomize (in this order) |
|---|---|---|---|
| +0x48 | line render mode (0..2) | 0 | `rand()%3` |
| +0x4c | max points per waveform | 2 | `rand()%512 + 10` |
| +0x50 | level window | 0 | `RandLongBiasLow(0, 2, 3)` |
| +0x54 | window frequency; colour ping-pongs 2× this per line | 1 | `rand()%4 + 1` |
| +0x58 | double "amplitude" (see above) | 0.2 | `RandDouble(0.1, 0.425)` |
| +0x60 | double rotation speed | 0 | `RandDouble(−0.13, 0.13)` |
| +0x68 | rotation mode: 0 speed·level², 1 speed·level, 2 speed, 3 none | 0 | `rand()%4` |
| +0x6c | line length = level × diagonal | 0 | `rand()%2 == 0` |
| +0x6d | mirror (copied to the waveform by OnSetParams) | 0 | `rand()%3 == 0` |
| +0x6e | second waveform | 0 | `rand()%3 == 0` |
| +0x70 | second waveform angle mode | 0 | `rand()%3` |
| +0x74 | `CTWaveformRender` | | |
| +0x100 | double angle | 0 | |
| +0x108 | double second-waveform offset | 0 | `RandDouble(−π/2f, π/2f)` |
| +0x110, +0x134 | `CTColor` A, B | random | |

Randomize then calls `OnSetParams` (vtable +0x2c; 0x4b0e04c2), which clamps +0x48 to 0..2, +0x4c to 10..1023,
+0x58 to 0.01..0.99, +0x50 to 0..2, +0x68 to 0..3, +0x54 to 1..20, and copies +0x6d to the waveform's mirror flag.
SizeChange is the empty stub. The constructor makes 4 `CTColor`s (in the line renderer, the waveform renderer, A,
B), each drawing two random colours: 24 `rand()`s before Alchemy's `srand`.

**NormalRender** (0x4b0e034b), with `rd` the render data and `level` = `rd+0x20`:
```
A.Advance(); B.Advance()
wave.SetRenderData(rd.front, rd.levels)
wave.SetupColorTransition(B.cur, A.cur, freq * 2)      // from B to A
wave.SetupRenderMode(mode); wave.line.blend = 0.1f
wave.SetupLevelsMode(points, ftol(amp) * rd.height /* = 0 */, window, freq)
r = sqrt((double)(w*w + h*h)) with w, h = rd+0x34/+0x38;  len = (float)(flag6c ? level * r : r)
wave.RenderWaveformRad(halfW, halfH, (float)(angle + π/2f), len)
if second:
    mode 0: angle2 -= speed * level * 0.5; a = angle2 + angle
    mode 1: a = angle2 + angle;  mode 2: a = angle
    wave.RenderWaveformRad(halfW, halfH, (float)a, len)
angle += mode 0: level*level*speed | 1: speed*level | 2: speed | 3: 0
```

## CTColor (0x24 bytes)

+0 current, +4 from, +8 to, +0xc counter, +0x10 length, +0x14 ping-pong, +0x18 count, +0x1c auto-random (1),
+0x20 max length (100). Ctor (0x4b0dc612): from = RandomColor(), to = RandomColor(), current = from.
- **RandomColor** (0x4b0dc077): `R = rand() & 0xff`, `G = rand() & 0xff`, `B = rand() & 0xff`.
- **InterpolateRGB(c1, c2, t)** (0x4b0dbfe7): per channel R, G, B: `c1 + RoundFloat((float)((c2 − c1) * t))`,
  added in 8 bits; top byte 0.
- **Setup(from, to, len, count)** (0x4b0dc09d): counter = 0; if `len < 1`, `len = SafeMod(rand(), max) + 1`;
  ping-pong = count > 1, and then length = len / count; current = from.
- **Advance** (0x4b0dc0f6): `++counter`. If `counter > length`: ping-pong → `Setup(to, from, count*length,
  count)`; else if auto-random → `Setup(current, RandomColor(), SafeMod(rand(), max), 1)` (the length's `rand()`
  is drawn first). Otherwise `current = InterpolateRGB(from, to, (float)fsin(counter/length * π/2f))`, with the
  sine stored to `float` straight from the x87 register (`Ext::to_f32`).

## CTLevelScale (0x1c bytes)

+0 points (100), +4 amplitude (50), +8 mirror (1), +0xc channel (2), +0x10 window (0), +0x14 frequency (2),
+0x18 `TimedLevel*`. **GetLevel(i)** (0x4b0dc1c8): with mirror and `i > points/2`, the sample index is
`points/2*2 − i`. The sample is waveform left, right, or `(l + r) * 0.5`. `v = amp * (1/128) * (s − 128)`. Window
0: `v * |fsin(i/points * freq * π_f)|`. Window 1: `v * k/half` with `half = points >> 1` and
`k = i < half ? i : 2*half − i`. Other windows: `v`. The window uses the unmirrored `i`.

## CTLineRender

+0 margin, +4 `h − margin`, +8 `w − margin`, +0xc `CTColor`, +0x30 hold colour, +0x34 mode, +0x38 surface,
+0x3c float blend.
- **SetupRenderMode(m)** (0x4b0dc30e): margin 0 / 1 / 9 for modes 0 / 1 / 2.
- **OnRenderPoint(p, x, y)** (0x4b0dc678): nothing if `x < 2 || y < 2 || x >= w−2 || y >= h−2` (and then the
  colour doesn't advance either). Mode 0: `*p = Interp(c, *p, 0.9f)`. Mode 1: `*p = c`, then right, left, down,
  up neighbours `= Interp(c, n, 0.3f)`. Modes 2–3: the same with `blend`, then **OnBlurPoint** (0x4b0dc372: each
  channel = (down + up + right + left + centre) / 5, top byte 0) on the 3×3 block, row by row, in place.
  Finally, unless the colour is held, `color.Advance()`.
- **DrawLine(x0, y0, x1, y1)** (0x4b0dc8f0): Bresenham over the longer axis (`err += short; if err > long`),
  starting at (x0, y0) and **leaving out the end point**. It first sets `color.length = long / color.count`.
- **DrawClippedLine** (0x4b0dcae0): draws directly if both ends are inside `[margin, max)`. Otherwise it gives up
  if both ends are beyond the same edge. Then slope `k = (float)((y1−y0)/(x1−x0))` (**1.0 for vertical
  lines**) and intercept `b = (float)(y0 − x0*k)`. It clips x0, then y0, then x1, then y1 to `[margin, max−1]`,
  recomputing the other coordinate with `RoundFloat((float)(x*k + b))` or `RoundFloat((float)((y − b)/k))`. It
  draws only if everything is inside afterwards.

## CTWaveformRender

vtable 0x4b0d21b4 (one entry, OnStartWaveformLine); +4 `CTLineRender`, +0x44 `CTLevelScale`, +0x60 max points (1),
+0x64 `CTColor`, +0x88 fixed colour (1; cleared by SetupColorTransition), +0x89 smooth colour (never set), +0x8a
mirror.
- **OnStartWaveformLine** (0x4b0dc4a9), the colour of the next segment: if fixed, the line colour = this colour.
  Otherwise `prev = color.cur; color.Advance()`, and the line colour is `prev` (held for the whole segment).
- **RenderWaveform(x1, y1, x2, y2)** (0x4b0dcca0):
  ```
  n = min(maxPoints, max(|dx|, |dy|) + 1);  scale.points = n
  a = fpatan(dy, dx) + π/2f;  cosA = (float)fcos(a);  sinA = (float)fsin(a)
  L = GetLevel(0); ox = (float)(cosA*L); oy = L*sinA            // oy stays in the register
  p = (R(x1 + ox), R(y1 + oy)); mirror: m = (R(x1 − ox), R(y1 − oy))   // R = inline RoundFloat on the register
  color.length = n / color.count; OnStartWaveformLine()
  for i in 1..n:
      t = (float)(i / (float)n); L = GetLevel(i)
      bx = (float)(dx*t + x1); by = (float)(dy*t + y1)
      q = (R(cosA*L + bx), R(L*sinA + by)); DrawClippedLine(p, q); p = q
      mirror: q' = (R(bx − (float)(cosA*L)), R(by − (float)(L*sinA))); DrawClippedLine(m, q'); m = q'
      OnStartWaveformLine()
  ```
- **RenderWaveformRad(cx, cy, a, len)** (0x4b0dcf57): `h = (float)(len * 0.5)`;
  `p1 = (R(fcos(a)*h) + cx, R(fsin(a)*h) + cy)`, `b = a + π_f` (53-bit register);
  `y2 = R(fsin(b)*h) + cy`, `x2 = R(fcos((float)b)*h) + cx`; RenderWaveform(p1, p2). Here `R` is `RoundFloat`
  of the product stored as `float`.

## Verification

`--effects 3` (WonderWave alone) and `--effects 0,3` (with Shift), synthetic levels: seeds 1–3 × 3000 frames
(with Shift), seed 4 × 3000 (alone), seed 5 × 3000 with `--cpu nommx` (with Shift). All are identical.
Mutation checks all fail as they should: the mode 0/1/2 blends, the blur divisor, slope 1 for vertical lines, the
line end point, the second waveform's angle step, rotation mode 0, the line-length flag, the ping-pong direction,
the colour easing, the segment colour and the amplitude bug. Three mutants of the offset rounding in RenderWaveform
(`to_f32` against double rounding, register against float rounding of the offsets) do **not** fail. They can't:
with amplitude 0 the offsets are always 0. SuperStar's real amplitude now tests them
(`docs/re/alchemy-superstar.md`).

> **Note:** a harness bug (fixed with SuperStar) shifted the option defaults: runs that didn't pass `--fps` and
> `--seed` used fps 12345, so the synthetic audio hardly changed, and seed 0. Those without `--paint` also got the
> test pattern every 30 frames. The diffs were valid (refdiff reads the settings back from `meta.txt`), but the
> runs exercised little level- and beat-driven behaviour. The runs below were redone with the real defaults.

Redone at 30 fps, 3000 frames each: `--effects 0,3` seeds 1 and 2, `--effects 3` seed 3, `--effects 0,3 --cpu nommx`
seed 4 are identical, and the level-driven mutants (rotation mode 0, line-length flag, second angle) still fail.
