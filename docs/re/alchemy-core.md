# Alchemy (mpvis.dll): core architecture

Binary: `mpvis.dll` 9.00.00.4503, image base `0x4b0d0000`. Names come from `mpvis.pdb` (public symbols,
see `mpvis_symbols.tsv`). Addresses are VAs. "obj" = the `CToleranceVis` object (the start of the C++ object,
not an interface pointer). The `IWMPEffects` interface pointer is `obj+0x7c`.

Pseudocode below is written to be **bit-exact** for porting: operation order, integer vs. float, truncation and
`rand()` call order all matter. Floats run on x87 with control word `0x027F` (53-bit, round-to-nearest), so
model `double` math as Rust `f64` and keep `float` constants as `f32 as f64`.

## 1. Frame pipeline

```
IWMPEffects::Render(levels, hdc, rc)                 CToleranceVis::Render        0x4b0da310
  if surfaces not allocated: Allocate()              (vtable +0x30)               0x4b0da98e
  if levels->state == play_state (2):
      RenderEffect(levels)                           CToleranceVis::RenderEffect  0x4b0da049
        if !obj.render_disabled (obj+0x429):         (debug key 'l')
          renderData.SetLevels(levels)               CToleranceRenderData::SetLevels 0x4b0dbd3b
          effects.Render(renderData)                 CToleranceEffects::Render    0x4b0db208
          renderData.pLevels = 0; renderData.sizeChanged = false
  front surface -> StretchBlt(hdc, rc)               CToleranceSurface::Render    0x4b0e18e2
```

* When the player isn't playing, nothing is rendered and the last frame is re-blitted.
* `IWMPEffects2::RenderWindowed`, which WMP9 actually calls, uses `Render(hdc)` above when not in D3D mode,
  and `RenderWindowedD3D` otherwise. The effects code is the same in both modes.
* `TimedLevel.timeStamp` is never read on this path.

## 2. Objects and layouts

### CToleranceVis (`obj`)
| off | field |
|---|---|
| +0x0d8 | `CToleranceRenderData renderData` |
| +0x3d8 | `CToleranceEffects effects` |
| +0x420 | `double` resolution scale, 0.75 (debug key `$` toggles 0.75/1.0) |
| +0x425 / +0x427 / +0x429 | debug toggles (keys `l`→0x429 disables rendering, `i`→0x42b, see §8) |

Constructor (0x4b0daaca): builds RenderData, then Effects (which constructs and **randomizes all effects**,
consuming `rand()`), and only then calls `srand(time(NULL))` and `timeBeginPeriod(1)`.

### CToleranceRenderData (`rd`, obj+0xd8), ctor 0x4b0dbbf8
| off | type | meaning |
|---|---|---|
| +0x08 | `TimedLevel*` | current levels (valid during render only) |
| +0x0c | bool | **sizeChanged**: init true; effects get `SetSize` on the next frame |
| +0x0d | bool | **frozen**: when true, cycle/step countdowns don't decrement (debug key Space) |
| +0x10 | int | frame counter |
| +0x14 | bool | **strong beat** this frame |
| +0x15 | bool | **weak beat** this frame |
| +0x18 | int | frames since weak beat |
| +0x1c | int | frames since strong beat |
| +0x20 | double | **level** (this frame) |
| +0x28 | double | level − 30-frame average |
| +0x30, +0x31 | bool | (0x31 = fullscreen sizing flag, written by Allocate) |
| +0x32 | bool | CPU has MMX (cpuid.1:edx bit 23) |
| +0x33 | bool | CPU has SSE (cpuid.1:edx bit 25) |
| +0x34, +0x38 | int | surface width, height |
| +0x3c | `CToleranceSurface*` | **front** (what gets displayed) |
| +0x40 | `CToleranceSurface*` | **back** |
| +0x44 | `CToleranceSurface*` | third surface |
| +0x48 | RECT | zoom rectangle: cleared every frame, written by BassBounce, read by nothing (`alchemy-bassbounce.md`) |
| +0x58 | `CMusicalChangeDetector` | dead code, see §9 |
| +0xa0 | `double[30]` | level history |
| +0x190 | int | history write index |
| +0x194/+0x20c/+0x284 | `CToleranceSurface` ×3 | storage that +0x3c/+0x40/+0x44 point to |

`CToleranceRenderData::Swap` (0x4b0dbae8) swaps +0x3c and +0x40. It is called only by effects that read one
surface and write the other (Blur, BlurSwitch, Shift).

### Surfaces
`CToleranceSurface`: width +0x1c, height +0x20, pixels +0x70 (32-bit XRGB, pitch = width*4,
`VirtualAlloc`'d), DirectDraw surface +0x64, DC +0x68.
* DirectDraw/GDI mode (`Allocate`, 0x4b0da98e): **384×288**. In fullscreen-sizing mode the width is taken from
  a field and the height is `min(h, ftol(...))`, clamped ≥ 50 (not decoded yet).
* D3D mode (`AllocateD3D`, 0x4b0da46b): square textures whose size comes from bitmap resources by window area
  `A = w*h`: `A < 30000` → #207 (128²), `A < 40001` → #208 (256²), `A < 1310001` → #209 (512²), else #210 (1024²).
  So in a normal WMP9 window Alchemy rendered at **512×512**. Bitmap #206 (64²) is unused.

## 3. Level and beat detection (`SetLevels`, 0x4b0dbd3b)

```c
rd.frameCount++;
SetRectEmpty(&rd.rect48);
rd.pLevels = levels;
musicalChangeDetector.NextSample(levels);           // no effect (§9)
int s = f[0][1] + f[0][3] + f[0][5] + f[1][2] + f[1][4] + f[1][6];   // f = levels->frequency, u8
double level = (double)s * 0.0008333333333333334;   // s / 1200
rd.level = level;
rd.hist[rd.histIdx] = level;
rd.framesSinceWeak++; rd.framesSinceStrong++;
rd.strongBeat = rd.weakBeat = false;
rd.histIdx = (rd.histIdx + 1) % 30;
double sum = 0; for (i = 0; i < 30; i++) sum += rd.hist[i];   // in index order
double avg = sum * 0.03333333333333333;
rd.levelMinusAvg = level - avg;
if (rd.framesSinceWeak > 9 && level > avg * (double)1.1f) {    // 1.100000023841858
    rd.framesSinceWeak = 0; rd.weakBeat = true;
    if (level > 0.9 && level > avg * (double)1.2f              // 1.2000000476837158
        && rd.framesSinceStrong > 20) {
        rd.framesSinceStrong = 0; rd.strongBeat = true;
    }
}
```
Note the asymmetric bins: channel 0 uses bins 1, 3 and 5; channel 1 uses bins 2, 4 and 6.

## 4. Random helpers

`rand()` is msvcrt's: `holdrand = holdrand*214013 + 2531011; return (holdrand >> 16) & 0x7fff`.

| name (PDB) | VA | definition |
|---|---|---|
| `SafeMod(a, m)` | 0x4b0dabe1 | `m < 1 ? 0 : a % m` (C `%`, a ≥ 0 here) |
| `RandLong(lo, hi)` | 0x4b0dac16 | `SafeMod(rand(), hi - lo + 1) + lo` |
| `RandLongBiasLow(lo, hi, n)` | 0x4b0dac56 | `r = hi; repeat n times: r = min(r, RandLong(lo, hi)); return r` |
| `RandDouble(a, b)` | 0x4b0dabb5 | `(b - a) * (double)rand() * 3.051850947599719e-05 + a` (1/32767), returned in ST0 |

## 5. Effects registry (`CToleranceEffects`, obj+0x3d8)

Layout: +0x04 `TArray<CToleranceRenderEffect*> effects` (data +0x08, count +0x0c), +0x14 cycle countdown
(frames), +0x18 current cycle index, +0x1c `TArray<CToleranceRenderCycle*> cycles` (data +0x20, count +0x24).

`AddEffects` (0x4b0db836) registers, in this order (index, class, weight → `effect+0x20` as float):

| idx | class | size | weight | type (+0x44) | name string | timer id |
|---|---|---|---|---|---|---|
| 0 | `CToleranceShift` (with 10 children, §7) | 0x380 | 1.0 | **3** | 103 "Shift" | 9 |
| 1 | `CToleranceBlur` | 0x550 | 1.0 | **2** | 101 "Blur" | 7 |
| 2 | `CToleranceBlurSwitch` | 0x50 | 0.2 | **2** | 102 "SwitchBlur" | 8 |
| 3 | `CTRenderWonderWave` | 0x158 | 1.0 | **4** | 108 "WonderWave" | 13 |
| 4 | `CTRenderSuperStar` | 0x188 | 0.5 | **4** | 107 "SuperStar" | 12 |
| 5 | `CTRenderBassBounce` | 0x68 | 0.5 | **7** | 115 "Bass Bounce" | 6 |
| 6 | `CTStrongRenderAtomBalls` | 0x1f0 | 0.9 | **4** | 113 (no string) | 17 |

Then one render cycle (`AddRenderCycle(name=104 "Standard Render Cycle", probability=1.0, minFrames=1500,
maxFrames=7500)`), with 8 steps (`AddRenderStep(type, minCount, maxCount, minFrames, maxFrames, flags)`):

| step | type | count | frames | flags | selects from |
|---|---|---|---|---|---|
| 0 | 3 | 1–1 | 90–500 | 0 | Shift |
| 1 | 4 | 1–2 | 50–350 | 2 | WonderWave / SuperStar / AtomBalls |
| 2 | 6 | 0–1 | 30–500 | 1 | *nothing has type 6* |
| 3 | 5 | 0–4 | 30–500 | 1 | *nothing has type 5* |
| 4 | 6 | 0–1 | 30–500 | 1 | *nothing* |
| 5 | 4 | 1–3 | 50–350 | 2 | WonderWave / SuperStar / AtomBalls |
| 6 | 5 | 0–2 | 30–500 | 1 | *nothing* |
| 7 | 7 | 0–1 | 50–400 | 1 | Bass Bounce |

The empty steps still consume `rand()` calls, so they must be emulated. **No step uses type 2, so Blur and
BlurSwitch are never scheduled** (see `enhancements.md`).

### CToleranceRenderCycle (0x28 bytes)
+0x00 minFrames, +0x04 maxFrames, +0x08 double probability, +0x10 `TArray<CToleranceRenderStep>` (data +0x14,
count +0x18), +0x20 name (BSTR). Ctor defaults: 1000, 5000, 1.0.

### CToleranceRenderStep (0x30 bytes, stored by value)
+0x00 type, +0x04 minCount, +0x08 maxCount, +0x0c minFrames, +0x10 maxFrames, +0x14 flags,
+0x18 `TArray<CToleranceRenderEffect*> selected` (data +0x1c, count +0x20), +0x28 countdown,
+0x2c bool forceRandomizeNext. Ctor defaults: 0, 1, 1, 50, 500, 0; countdown 0.

## 6. Scheduling

### `CToleranceEffects::Render(rd)` (0x4b0db208)
```c
if (cycles.count == 0) return;
if (rd.sizeChanged)
    for each effect e (registry order): e->SetSize(rd.width, rd.height);       // vtable +0x0c
if (!rd.frozen) cycleCountdown--;
if (cycleCountdown < 1) {
    do {
        curCycle = SafeMod(rand(), cycles.count);
        r = rand() % 1000;
    } while (r > _ftol(cycles[curCycle].probability * 1000.0));                 // _ftol truncates
    c = cycles[curCycle];
    cycleCountdown = SafeMod(rand(), c.maxFrames - c.minFrames) + c.minFrames;  // note: no +1
}
for each step s in cycles[curCycle] (in order): s.Render(&effects, rd);
```
Initial state: `cycleCountdown = 0`, so the first frame selects a cycle (3 `rand()` calls).

### `CToleranceRenderStep::Render(effects, rd)` (0x4b0db0dd)
```c
if (!rd.frozen) countdown--;
if (countdown < 1) SelectEffects(effects);
for each e in selected (in selection order):
    if (e.hasMMX /*+0x3c*/ && rd.hasMMX) e->MMXRender(rd);   // vtable +0x18
    else                                 e->NormalRender(rd); // vtable +0x1c
    // fade state machine (per effect), read by the effects themselves
    switch (e.fadeState /*+0x28*/) {
    case 1: /* fading in */  if (e.fadeCounter++ >= e.fadeLength) { e.fadeState = 0; e.fadeCounter = 0; } break;
    case 0: /* steady */     if (countdown <= e.fadeLength) e.fadeState = 2; break;
    default: /* 2: fading out */ e.fadeCounter++; break;
    }
```
`fadeCounter` +0x2c, `fadeLength` +0x30. On real Windows with MMX, effects with `hasMMX` (Blur only, so far)
run their MMX path. The port must match the MMX output, and the harness runs the MMX path.

### `CToleranceRenderStep::SelectEffects(effects)` (0x4b0daf1f)
```c
for each e in selected: e.selected /*+0x24*/ = false;
selected.clear();
int draws = (flags & 2) ? 10 : ((flags & 1) << 1 | 1);   // flags 0 → 1, 1 → 3, 2 → 10
int n = RandLongBiasLow(minCount, maxCount, draws);
countdown = RandLong(minFrames, maxFrames);
for (int tries = 100; n > 0 && tries > 0; ) {
    int idx = --tries;                                     // 99, 98, ..., 0
    if (idx >= effects.count) idx = RandLong(0, effects.count - 1);
    e = effects[idx];
    if (e.type != type || e.selected) continue;
    if (!(RandDouble(0.0, 1.0) <= (double)e.weight)) continue;   // compared in x87 precision
    selected.append(e);
    if (!forceRandomizeNext) e->Randomize();             // vtable +0x14
    else { e->ForceRandomize(); forceRandomizeNext = false; } // vtable +0x10
    e.fadeState = 1; e.fadeCounter = 0;
    int len = countdown / 3;
    if (RandLong(10, 90) < len) len = RandLong(10, 90);    // two separate draws!
    e.fadeLength = len;
    e.selected = true;
    n--;
}
```
With 7 effects, tries 99…7 draw a random index and tries 6…0 sweep the indices downwards.

`CToleranceEffects::RandomizeRenderStep(type, force, arg)` (0x4b0dae2c), used by the debug keys: finds the
first step of `type` in the current cycle. If `force` is set, it zeroes that step's countdown and sets
`forceRandomizeNext`. Otherwise it calls `ForceRandomize(arg)` on every selected effect.

## 7. Effect base class (`CToleranceRenderEffect`)

Ctor 0x4b0dbebe. Fields:
| off | meaning | default |
|---|---|---|
| +0x08, +0x0c | width, height | |
| +0x10, +0x14 | width>>1, height>>1 | |
| +0x18 | double `sqrt(w*w + h*h) * 0.5` (int math, then fsqrt) | 0 |
| +0x20 | float weight | 1.0 |
| +0x24 | bool selected | 0 |
| +0x28 | fade state (0 steady, 1 in, 2 out) | 0 |
| +0x2c | fade counter | 1 |
| +0x30 | fade length | 1 |
| +0x34 | name string id | 0 |
| +0x38 | debug name | "Unnamed Effect" |
| +0x3c | bool hasMMX path | 0 |
| +0x40 | timer id | 6 |
| +0x44 | type | 5 |

vtable (base at 0x4b0d20e4):
| slot | off | method |
|---|---|---|
| 0 | +0x00 | scalar deleting dtor |
| 1 | +0x04 | GetChildCount |
| 2 | +0x08 | GetChild |
| 3 | +0x0c | **SetSize(w, h)**: stores the fields above, then calls SizeChange |
| 4 | +0x10 | **ForceRandomize(arg)**: base calls Randomize |
| 5 | +0x14 | **Randomize()** |
| 6 | +0x18 | **MMXRender(rd)** |
| 7 | +0x1c | **NormalRender(rd)** |
| 8 | +0x20 | **SizeChange()** |
| 9–11 | +0x24.. | parameter hooks (`_GetParamEntries` / `OnSetParam(s)`), no-ops in the base |

The base `MMXRender` and `NormalRender` are no-ops (one shared stub); in particular the base `MMXRender` does
**not** fall back to `NormalRender`.

Several base slots point at shared stubs that the linker folded together. That's why the PDB names them
`DDrawError` / `CToleranceShift::OnSetParams`.

`CToleranceShift` (index 0) owns 10 shift sub-effects, added in this order: 4× `CToleranceShiftOScope`,
2× `CTShiftLinear`, 2× `CTShiftStretch`, 2× `CTShiftSnafu`. Shared helpers: `CTColor` (RandomColor,
SetupColorTransition, AdvanceColorTransition, InterpolateRGB), `CTLineRender`/`CTWaveformRender`, `CTJBall`,
`CTLevelScale`. These are documented per effect later.

## 8. Debug keys (`CToleranceVis::OnKey`, 0x4b0d9ef4)
| key | effect |
|---|---|
| Space (0x20) | toggle `rd.frozen`: cycle and step countdowns stop |
| `$` (0x24) | toggle resolution scale obj+0x420 between 0.75 and 1.0, then reallocate |
| `M` (0x4d) | `RandomizeRenderStep(3 /*Shift*/, false, 1)` |
| `m` (0x6d) | `RandomizeRenderStep(3, false, 0)` |
| `l` (0x6c) | toggle obj+0x429: skip rendering (freeze frame) |
| `i` (0x69) | toggle obj+0x42b (probably a stats overlay; `TextOutW`/`LogFrame` exist) |

## 9. Dead and incidental code
* `CMusicalChangeDetector` (rd+0x58): `NextSample` calls `CalculateCurrentLevel` (the average of both channels'
  frequency bins `center±halfWidth`) and **discards the result** (`FSTP ST0`). It has no effect.
* `IWMPEffects::SetCurrentPreset` returns S_OK without doing anything. There is one preset, "Random".

## 10. Determinism notes for the port and harness
* `rand()` is called **before** `srand(time())`: every effect constructor calls `Randomize`, and the
  `CTColor` constructors call `RandomColor`. The pre-srand state persists in effect fields (for example colors).
  In WMP it depends on earlier `rand()` use on the UI thread. The harness starts from msvcrt's default `holdrand = 1`.
* The D3D device is created with `D3DCREATE_FPU_PRESERVE` (flags 0x22, `DoCreateDevice` 0x4b0da5fa), so the
  x87 precision stays at the process default (53-bit) in D3D mode as well.
* Checked by hand against the harness's `--trace-rand` log (seed 12345, frame 0, callers resolved with
  `mpvis_symbols.tsv`): 3 cycle-selection calls (`CToleranceEffects::Render+0x5a/+0x70/+0xa9`), then per step
  `draws` + 1 + index-try `RandLong` calls, `RandDouble` weight checks, the effect's `Randomize`, and 1–2
  `RandLong(10,90)`. Steps of types 5/6 show the expected 3 + 1 + 93 pattern when `n > 0`, and 3 + 1 when `n = 0`.
  This hasn't been checked mechanically yet: the Rust scheduler should be tested against `rand.txt`.
