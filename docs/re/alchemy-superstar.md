# Alchemy: SuperStar (`CTRenderSuperStar`)

Registry index 4, type 4 (foreground), weight 0.5, name string 0x6b, timer id 12. A star polygon of waveforms
around the centre: the bass sets its size, the treble its spin. Port: `crates/wmpvis-core/src/alchemy/superstar.rs`,
drawing with the helpers in `wave.rs` (`docs/re/alchemy-wonderwave.md`). Pixel-exact against the harness.

## Layout (ctor 0x4b0dfca0)

| offset | field | Randomize (0x4b0dfd98), in this order |
|---|---|---|
| +0x48 | `CTLineRender`: constructed, never used | |
| +0x88 | double radius scale | `RandDouble(0.2, 1.0)` |
| +0x98 | points N | `rand()%12 + 3`; if 5 or 6: `rand()%3 == 0 ? +15 : +2` |
| +0x90 | double spin speed | `RandDouble(−0.3, 0.3)` |
| +0x9c, +0xc0 | `CTColor` A, B | |
| +0xe8 | double angle (0) | |
| +0xf8 | `CTWaveformRender` | |

The constructor builds the line renderer, A, B and the waveform renderer, in that order: 5 `CTColor`s, 30 `rand()`s
before `srand`. The ctor leaves +0x88/+0x90/+0x98 unset, which is harmless because the scheduler randomizes an
effect before its first render. SizeChange and OnSetParams are the empty stub.

## NormalRender (0x4b0dfe21)

```
bass   = f[1][4] + f[1][6] + f[1][2] + f[0][5] + f[0][3] + f[0][1]                  // spectrum bytes
treble = f[1][0x1f8] + f[1][0x1fa] + f[1][0x1f6] + f[0][0x1f9] + f[0][0x1f7] + f[0][0x1f5]
R      = (bass * 0.0008333333333333334) * ((rd.h >> 1) * scale)
spin   = treble * 0.0016666666666666668
jump   = (N >> 1) + 1, plus 1 more if N is 10 or 14
step   = (2π_f / N) * jump                       // 2π_f = 6.2831854820251465
angle += spin * speed; if angle > 2π_f: angle −= 2π_f     // never wrapped below 0
p      = (ftol(fcos(angle)*R) + (rd.w>>1), ftol(fsin(angle)*R) + (rd.h>>1))
A.Advance(); B.Advance()
wave.SetRenderData(rd.front, rd.levels)
wave.SetupColorTransition(A.cur, B.cur, 3)
wave.SetupRenderMode(3)        // draws like mode 2; the margin is left as it was (0)
wave.line.blend = 0.5f
wave.SetupLevelsMode(50, 50, 0, 2)   // 50 points, amplitude 50, |sin| window, 2 half periods
a = angle
for i in 0..=N:                // N + 1 segments
    a += step
    q = (ftol(fcos(a)*R) + w/2, ftol(fsin(a)*R) + h/2)
    wave.RenderWaveform(p, q); p = q
```

Unlike WonderWave, the amplitude here is real (50), so the waveforms wiggle with the audio.

## Verification

`--effects 0,4` (with Shift) seeds 1 and 2, `--effects 4` seed 3, `--effects 0,4 --cpu nommx` seed 4, 3000 frames
each with synthetic levels at 30 fps: all identical. Mutation checks that fail: points per segment, the extra jump
for N = 14, the +15 points, the spin scale, the blend, the colour direction, the segment count, the channel
average and the `|sin|` window in `CTLevelScale`, and register vs float rounding of the waveform offsets inside
`RenderWaveform`'s loop. Mutants that don't fail, all expected:
- the mirrored-waveform rounding: SuperStar never mirrors;
- `points/2 < i` vs `<=`: with 50 points both pick the same sample;
- the angle wrap threshold: subtracting 2π doesn't move a point, except through rounding;
- double vs single rounding of `cosA`, and register vs float rounding of the first point: only rounding ties.
