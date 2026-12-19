# Alchemy: AtomBalls (`CTStrongRenderAtomBalls`)

Registry index 6, type 4 (foreground), weight 0.9, name string 0x71, timer id 17. A ball that wanders around the
screen and its mirror image through the centre. A spring that follows the bass sets their size. On a weak beat
they swell, switch to the inverse colour and are joined by a waveform for 5 frames. Port:
`crates/wmpvis-core/src/alchemy/atomballs.rs`, pixel-exact against the harness.

## Layout (ctor 0x4b0e053a)

| offset | field | ctor | Randomize (0x4b0e066d), in this order |
|---|---|---|---|
| +0x48 | `CTJBall` | see below | x = `SafeMod(rand(), w)`, y = `SafeMod(rand(), h)`, vx, vy = `RandDouble(−2, 2)` each |
| +0x88 | `CTLineRender`: constructed, never used | | |
| +0xd0 | double target size | | `RandDouble(9, 30)` |
| +0x138 | double stiffness | 0 | 1.0 |
| +0x158 | double damping | 0.5 | `RandDouble(0.5, 0.9f)` |
| +0x148 | double mass | 1.0 | 1.0 |
| +0xd8 | double, never read | | `rand()%15 == 0 ? RandDouble(9, 30) : target` |
| +0x130 | double size | 0 | target |
| | | | `SetBounceSize(RoundFloat(target))` (never read) |
| +0xe0 | `CTColor` A (ball) | | `len = rand()%50+5; to = RandomColor(); from = RandomColor(); Setup(from, to, len, 1)` |
| +0x104 | `CTColor` B (rim) | | the same |
| +0x128 | bool inverted | 0 | |
| +0x140 | double spring velocity | 0 | |
| +0x150 | double level push | 0.8f | |
| +0x160 | int waveform frames | 0 | |
| +0x164 | `CTWaveformRender` | | |

Construction order: the ball (no `rand()`), the line renderer, A, B, the waveform: 30 `rand()`s, 10 `RandomColor`s.

`CTJBall` (0x4b0dc4f9): +0 x, +8 y, +0x10 vx, +0x18 vy (doubles, 0), +0x20 friction 0.8f, +0x28/+0x2c bounce size
(never read), +0x30/+0x34 rectangle w, h, +0x3c bounced flag.
- `SetBounceRect(w, h)`: stores the rectangle; an axis whose position is beyond it is reset to the middle (`w >> 1`).
- `Move`: `x += vx; y += vy`. Per axis: outside `[0, w]` (strictly) reverses the velocity and sets `bounced`;
  otherwise the velocity is multiplied by the friction. The position is never clamped.

SizeChange (0x4b0e0a5c): `SetBounceRect(w, h)`, then if `w < x || h < y`, re-place the ball at
`RandDouble(0, w)`, `RandDouble(0, h)`. That can't happen, because `SetBounceRect` has just pulled it inside.

## NormalRender (0x4b0e0ac1)

```
ball.Move()
if !ball.bounced: vx += ±level; vy += ±level          // sign = (rand()%2)*2 − 1, one rand() each
(bx, by) = (RoundFloat((float)x), RoundFloat((float)y)); (mx, my) = (w − bx, h − by)
strength = (float)level
velocity += (target − size) * stiffness * (1/mass)
velocity  = (push * level * (1/mass) + velocity) * damping
size += velocity
r = ftol(size * level) + 1; r1 = r2 = r
if weak beat (rd+0x15): strength = 0.4f; inverted = !inverted; r1 = r2 = 2r; waveFrames = 5
else if waveFrames: r1 = RoundFloat((float)(waveFrames * 0.4 * r))          // only the first ball
if waveFrames:
    wave.SetRenderData(front, levels)
    wave.SetupColorTransition(A.cur, B.cur, rand()%6 + 1)
    wave.SetupRenderMode(1); wave.SetupLevelsMode(500, 50, 0, 2)
    wave.RenderWaveform(bx, by, mx, my); waveFrames−−
DrawBall(bx, by, r1, strength); DrawBall(mx, my, r2, strength)
A.Advance(); B.Advance()
```

## DrawBall (0x4b0e07e3)

```
color = inverted ? 0xffffff − A.cur : A.cur
for x in cx−r ..= cx+r, y in cy−r ..= cy+r:          // x outer; skipped if unsigned x ≥ w or y ≥ h
    t = (r² − (dx² + dy²)) / r                        // double; NaN when r = 0
    p = pixel
    if t >= 1:     p = InterpolateRGB(color, p, (float)(fcos((1/r * t)² * 1.5707964f) * strength)); write p
    if −3.14f < t < 3.14f:  pixel = InterpolateRGB(p, B.cur, (float)((fcos(|t|) + 1) * 0.5))
```

The disc is blended towards the ball colour by `strength` at its centre and not at all at `t = 1`. The rim
(about 1.5 pixels either side of the edge) is blended towards B: fully at the edge, fading out as `|t|` nears π.

## Verification

`--effects 0,6` (with Shift) seeds 1 and 2, `--effects 6` seed 3, `--effects 0,6 --cpu nommx` seed 4, 3000 frames
each, synthetic levels at 30 fps: all identical. Mutation checks that fail: the kick only without a bounce, the
radius +1, the beat strength, inversion, the waveform frames, levels mode and render mode, the first-ball-only
shrink, the disc blend direction, the colour setup order and length, the `rand()%15` draw for +0xd8. Coarse
mutants of the friction, both bounce edges, the push, the mass and the clip rectangle also fail, so those paths
are live. Mutants that don't fail, all expected:
- `push / mass` vs `push`: mass is always 1;
- `fcos(|t|)` vs `fcos(t)`: cosine is even;
- the exact friction constant (0.8f vs 0.8), `>` vs `>=` at the edges, `RoundFloat` vs `f64::round` for the ball
  position, the 3.14f bounds and single vs double rounding of both cosines: rounding ties only.
