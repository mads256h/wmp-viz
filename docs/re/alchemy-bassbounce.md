# Alchemy: BassBounce (`CTRenderBassBounce`)

Registry index 5, type 7 (bass), weight 0.5, name string 0x73 ("Bass Bounce"), timer id 6. It draws nothing. It
writes a centred zoom rectangle to RenderData +0x48 that shrinks on strong beats, so the picture would jump
closer on the bass and ease back. Port: `crates/wmpvis-core/src/alchemy/bassbounce.rs`.

## The rectangle is never used

`SetLevels` clears RenderData +0x48 every frame (`SetRectEmpty`) and BassBounce writes it (`CopyRect`). The only
reader is `CToleranceSurface::Render` at vtable +0x0c (0x4b0e197b): if the rectangle is not empty it does a
DirectDraw `Blt` of that part of the surface to the whole window, otherwise a plain `BltFast`. Nothing calls that
method:
- `CToleranceVis::Render` (the GDI path WMP9 uses) calls vtable +0x10, a `StretchBlt` of the whole surface;
- `RenderWindowedD3D` calls vtable +0x08, which draws a textured quad of the whole surface.

So **in WMP9 BassBounce has no visible effect**: it's a feature of an earlier DirectDraw presenter. It still
has to be ported exactly, because the scheduler selects it (a bass-type step, `s(BASS, 0, 1, 50, 400)`) and its
Randomize calls `rand()` three times. With a do-nothing placeholder, a full-Alchemy run diverges two frames
after BassBounce is first picked.

## Layout (ctor 0x4b0e0cd9, no `rand()`)

| offset | field (`_GetParamEntries` name) | ctor | Randomize (0x4b0e0d98) |
|---|---|---|---|
| +0x48 | double `BassJump`: scale after a strong beat | | `RandDouble(0.13, 0.25)` |
| +0x50 | double `Hover`: wobble depth | | `RandDouble(0.05, 0.2)` |
| +0x58 | int `BounceFrame`: wobble period | 40 | `RandLong(25, 55)` |
| +0x5c | float scale | 1.0 | |
| +0x60 | int frames since the beat | | |

Randomize ends with OnSetParams (0x4b0e0f3e): clamp +0x48 and +0x50 to [0.01, 0.99] and +0x58 to [5, 500] (never
needed), frame = 0, scale = 1.

## NormalRender (0x4b0e0df0)

```
if strong beat (rd+0x14) and fade != out: frame = 0; scale = (float)BassJump
keep = 15; weight = 1.0f; h = (float)Hover
wave = (float)(fsin(SafeMod(frame, period) / period * 2π_f) * h + (1 − h))   // 2π_f = 6.2831855f
if fade == out:
    t = 1 − fadeCounter / fadeLength
    wave = (float)(wave * t + (1 − t)); keep = t * 15 (not rounded to float); weight = (float)(16 − keep)
v = (wave * weight + keep * scale) * 0.0625f; scale = (float)v; if v > 1: scale = 1   // compares the double
frame++
x0 = ftol(w − w * scale) / 2; y0 = ftol(h − h * scale) / 2     // signed halving, truncating
rd.rect = (x0, y0, w − x0, h − y0)
```

Normally `keep + weight = 16`, so the scale eases from `BassJump` towards the hover wave, 1/16 of the way per
frame. While fading out, the wave is pulled towards 1 and the easing speeds up.

## Verification

The frames can't show the rectangle, so the harness writes RenderData +0x48 to `zoom.raw` each frame and
`wmpvis-refdiff` compares it too. `--effects 5` seed 1 (394 frames with BassBounce active, down to 21 % of the
picture), `--effects 0,4,5` seed 2, and full Alchemy without `--effects` seed 3 (SSE) and seed 4 (`--cpu nommx`,
716 BassBounce frames), 3000 frames each: frames and rectangles all identical. These are the first full-Alchemy
runs that match. Mutation checks that fail: weak vs strong beat, no jump while fading out, the 15/16 easing,
the fade direction, the frame counter, the period range, and clearing the rectangle each frame. Mutants that don't
fail, all expected: the 2π and hover constants as double, comparing the float vs the double against 1 (rounding
only, invisible at whole pixels), and `ftol(x)/2` vs `ftol(x/2)` (the same for positive x).
