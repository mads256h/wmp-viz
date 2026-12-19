# Bars and Waves (wmp.dll)

Ported as `wmpvis_core::wmp::Bars` (with the drawing library in `wmp::dib`); pixel-exact against the original under
the harness (see "Verification"). `wmp.dll` 9.00.00.4503, base 0x4b5b0000, no PDB, BBT-optimized.
Offsets are from the **object** (the property interface at +0; `IWMPEffects` is at +0x10, so the `IWMPEffects`
methods' own offsets are 0x10 lower).

## Creation

ATL object map entry (table 0x4b9b1b98): CLSID `{48501FF0-F6A9-11D2-9435-00A0C92A2F2D}`, `CreateInstance`
0x4b8cb3ea → 0x4b8cb3c2 (no aggregation) → 0x4b8cb366: `new(0x2b670)`, ctor 0x4b8cb332, QI.
`UpdateRegistry` 0x4b60f99d (registers "Bars"). Ctor 0x4b8cb332 → base ctor 0x4b8cb0f2. Vtables: +0 0x4b5bf7f8
(property interface), +4 0x4b5df61c, +0x10 0x4b5b9ff8 (`IWMPEffects`). No `srand`: bars use the process's `rand()`.

## `IWMPEffects` (vtable 0x4b5b9ff8)

| method | address | |
|---|---|---|
| Render | 0x4b8ca1df | below |
| MediaInfo | 0x4b8c936a | channel count → +0x57c |
| GetCapabilities | 0x4b5ba035 | 0, so the host passes spectrum **B** (`wmp-spectrum.md`) |
| GetPresetCount | 0x4b82ae88 | 4: Bars, Ocean Mist, Fire Storm, Scope |
| SetCurrentPreset | 0x4b8ca483 | 0..3, else `E_INVALIDARG`; index → +0xa5cc |
| DisplayPropertyPage, GoFullscreen, RenderFullScreen | 0x4b610dfd | `E_NOTIMPL` |

## Properties (vtable 0x4b5bf7f8; each setter notifies its listeners)

| vt | field | ctor | meaning | after setting |
|---|---|---|---|---|
| +0x20 | +0x590 mode 0..4 | 1 | 0/1/2 = 20/50/1024 bars, 3 scope, 4 dots | reset trails |
| +0x28 | +0x588 peaks (bool, only if changed) | 1 | | reset trails |
| +0x30 | +0x584 peak hold frames (≥ 0) | 0 | | |
| +0x38 | +0x568 peak acceleration (f32) | 0.2 | | |
| +0x40 | +0x570 peak start speed (f32) | 1.0 | | |
| +0x48 | +0x564 bar acceleration (f32) | 0 | | |
| +0x50 | +0x56c bar start speed (f32) | 5.0 | | |
| +0x58, +0x60, +0x68 | +0x598 background, +0x5a0 bar, +0x5a8 peak | 0, 0xffff00, 0xff | strings → `COLORREF` (0x4b61269c; may name a system colour) | ramps |
| +0x70 | +0x5b0 gap (≥ 0) | 1 | | reset trails |
| +0x78 | +0x578 bar width (≥ 0, 0 = fit) | 0 | | reset trails |
| +0x80 | +0x574 gain (f32 ≥ 0) | 1.0 | | |
| +0x88 | +0x58c fade step (< 0x100) | 20 | | ramps |
| +0x90 | +0x594 fade 0..4 | 0 | | reset trails |
| +0x98 | +0xa5c9 bool | 0 | transparent mode (colour key, different blit); not ported | |

Presets set the background to 0, the bar/peak colours, and then call setters; **only those listed**, so the rest
carries over from earlier presets:

| preset | bar, peak `COLORREF` | setters |
|---|---|---|
| 0 Bars | 0x20b000, 0xff2020 | fade 0, width 5, bar speed 4.0, hold 4, mode 1, gap 1 |
| 1 Ocean Mist | 0xff0000, 0xffffff | width 0, bar speed 4.0, fade 4, step 20, mode 2, gap 0 |
| 2 Fire Storm | 0xa5ff, 0xff | width 0, bar speed 4.0, fade 1, step 15, mode 2, gap 0 |
| 3 Scope | 0xa0ffa0, (unchanged) | fade 0, mode 3, gap 0 |

All presets also clear the bar and peak state (+0x5b8, +0x45b8).

## Render (0x4b8ca1df)

1. W×H from the RECT. If the state is stopped: `FillRect` the RECT with the background and return.
2. `skip` = paused, or the time stamp equals the last drawn one (+0xa5c0, initially 0).
3. A surface (`wmp::dib`, +0x20) of W×H at the DC's depth (`GetDeviceCaps(BITSPIXEL)`, at least 8) is (re)created
   when missing or when the size/depth changes: reset trails (0x4b8c97ac), colour ramps (0x4b8c96b3), dirty = all,
   fill with the background.
4. Unless `skip`: begin frame (0x4b8c9a1c), draw by mode, remember the time stamp.
5. Present (0x4b8dcd55).

**Begin frame**: if `H > 1`, step ≠ 0xff and fade ≠ 0: trails (0x4b8c97d6) with shift 1 (fade 1..3) or 0 (fade 4):
history entries in `0..H` move down by the shift, trails on, ring position − 1 (mod 16), fill. Otherwise just fill.
(A pending colour change instead resets everything and fills.)

**Bars** (0x4b8c9cad, `n` = 20, 50 or 1024; its third argument, 1.3/1.09/0, is never read): width `w` = +0x578 or
`max(1, (W − (n−1)·gap)/n)`; `count = min(n, W/(w+gap) + 1)`; `margin = max(0, W − (w+gap)·count) >> 1`.
Band edges (0x4b8c9c55, when +0xa5d0 ≠ `n`, then +0xa5d0 = `count`): `r = exp(ln(1102.5)/count)`, edge `i` =
`(float)(20·rⁱ)` with the product kept in double. Bands (0x4b8c9b3b) for channel 0, and channel 1 if +0x57c > 1:

    bin_width = 22030.0f / 1024; bin = 0; cur = power[s[0]]; rem = 1.0
    per band: w = (edge[b+1] − edge[b]) / bin_width; acc = 0f
        while w > 0: m = min(w, rem); acc = (float)(cur·m + acc); w −= m; rem −= m
                     if rem ≤ 0: bin++; stop the band at 1024; cur = power[s[bin]]; rem = 1; w = (float)w
        out[b] = dB(acc)        (the analyser's dB tables: identical copies at 0x4b9c8c00 / 0x4b9cac00)

`power` (0x4b9cb000, f32) is 10^(8i/255) written to 7 significant digits, with 23 entries 1–2 ulps off; the port
carries those 23 as bit patterns. Per bar: `v = ftol(byte·H · (1/255.0f) · gain)`, and if `v > 0`,
`v += rand()·20/0x7fff − 10`; stereo takes the larger of the two channels (each with its own `rand()`, only when
positive). Bar value (0x4b8c9217): if `stored < v`, `stored = v`, speed = start speed; else return
`max(stored, 0)`, then `stored −= ftol(speed)`, `speed += accel`. Peak (0x4b8c92a0) the same with a hold counter
(+0x584 frames; a new peak below 1 zeroes the speed and keeps the counter). Drawing: x0 = `(gap+w)·i + margin`,
x1 = `min(x0+w−1, W−1)`; bar (0x4b8c985b) from `H − v` to the bottom (`v < 1` → none; at most `H − 2`);
peak (0x4b8c9942) as a line at `H − p` if `p ≥ max(1, bar top)`.

**Trails**: a 16-slot ring of heights per element (bar `2i`, peak `2i+1`; +0xb66c, −1 = none) and 16-colour ramps
(+0xb5ec bars, +0xb62c peaks) from the colour towards the background by the step per channel (0x4b8c9629). Bars draw
newest first, each older height only above all newer ones, until a ramp colour equals the background. Peaks draw
oldest first.

**Scope** (0x4b8c94b9): left waveform; `m = min(W,H) >> 1`, `scale = (float)(m/256)`,
`y(s) = ftol(s·scale) + (H>>1) − (m>>1)`. W ≤ 1024: `step = (float)(1024/W/1024)`, a float accumulator, sample
`trunc(1024·(step + acc))` (the sum before rounding), lines from x−1 to x. W > 1024: samples 1..1023 at
`x = ftol(i/1024·W)`.

**Dots** (0x4b8c9419): columns 1..min(W,1024)−1, `y = clamp(ftol((s−128)/128·(H−1)) + H/2, 0, H−1)`.

## Drawing library and presentation (`wmp::dib`)

A DIB section, bottom-up, top-down coordinates in the API. Primitives for 8/15/16/24/32 bpp; only 32 is ported
(`COLORREF` → `0x00RRGGBB`, 0x4b8dcfb2). Fill rect 0x4b8dd9b2 (inclusive, clipped; one column → 0x4b8dd7f2),
horizontal line 0x4b8dd5e2, Bresenham 0x4b8dd11e (not clipped: both ends must be inside), pixel 0x4b8ddcf2, fill
0x4b8dde6e (a new colour fills everything, the same colour only the dirty rectangle; empties it). All grow a dirty
rectangle (+0x518..+0x524). Present: `FillRect` the previous rectangle minus the dirty one with the fill colour,
then `SetDIBitsToDevice` the dirty one. The previous rectangle is the whole surface every 250 ms, or always when
the DC has no window (the harness's memory DC, and the port's model).

## Verification

`harness --vis bars` (with `--preset`, `--set OFF=VAL` for property setters, `--peek` for memory dumps) and
`wmpvis-refdiff`: identical frames for the ctor defaults, all four presets, modes 0 and 4, fades 1–4, gain and
acceleration changes, no peaks, fixed widths and gaps, sizes 40×30, 333×77, 384×288, 1060×400, 1100×300 and
1200×200, synthetic and real (spectrum B of `sadiff` music) levels, and uniformly random spectra. The band edges
match a `--peek` dump. Mutants: dropping the band width's float reload is caught (random-spectrum stress capture);
the 23 table exceptions and the accumulator's rounding order survive (ulp-level, below the dB quantisation), as
for the analyser. Not covered: the stopped/paused paths, the transparent mode (+0xa5c9), depths other than 32.
