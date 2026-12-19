# Spikes (wmp.dll)

Ported as `wmpvis_core::wmp::Spikes`; pixel-exact against the original under the harness (see "Verification").
Offsets are from the **object**: the property interface at +0, `IWMPEffects` at +4 (methods' own offsets are 4
lower).

## Creation

Object map entry: CLSID `{4B657E70-08EF-11D3-9447-00A0C92A2F2D}`, `CreateInstance` 0x4b8d45a7 → 0x4b8d457f →
0x4b8d4529: `new(0x2568)`, ctor 0x4b8d44f5 → 0x4b8d437a. Vtables: +0 0x4b5bf898 (properties), +4 0x4b5b9fc0
(`IWMPEffects`), +8 0x4b60eecc. `UpdateRegistry` 0x4b60fac9.

| `IWMPEffects` | address | |
|---|---|---|
| Render | 0x4b8d3813 | below |
| MediaInfo | 0x4b8d33be | channel count → +0x1c |
| GetCapabilities | 0x4b5ba035 | 0 (so spectrum B, which Spikes doesn't read anyway) |
| GetPresetCount | 0x4b8d342b | 2: "Spike", "Amoeba" |
| SetCurrentPreset | 0x4b8d344f | 0..1; index → +0x2564 |

| property (vt) | field | ctor | |
|---|---|---|---|
| +0x20 | +0x2538 background (string → `COLORREF`) | 0 | |
| +0x28 | +0x2540 ray colour | 0x10 | |
| +0x30 | +0x254c dots (0..1) | 0 | end points only |
| +0x38 | +0x2534 decay (f32 ≥ 0) | 3.0 | |
| +0x40 | +0x2560 transparent (bool) | 0 | not ported |

Presets: 0 "Spike" = lines, decay 3.0, colour `#010000` (`COLORREF` 0x000001), background black; 1 "Amoeba" = dots,
decay 2.0, colour `#10FF10`, background black.

## Render (0x4b8d3813)

1. W×H from the RECT; nothing if either is 0. Stopped: `FillRect` with the background, return.
2. `skip` (+0x2550) = paused, or the time stamp equals the last one (+0x2558). Unlike Bars, a skipped frame is
   still drawn, from the stored levels.
3. +0x2548 = min(W, H). A 32-bit surface (8-bit on palette displays) is (re)created on size/depth changes and
   cleared to the background every frame (0x4b725041).
4. 256 rays, angle `a` from 0 in steps of `fadd qword 0x3f8921fb54442d11` (π/256 a few ulps short), kept in
   double. Per ray and channel, level `v` (0x4b8d3296) from the **waveform**:
   - skip: `ftol(stored)`;
   - else `s = wave[ch][i] >> 1` (0..127, 64 = silence); if `s > stored`: `stored = s`, `v = s`; else
     `v = max(ftol(stored), 64)` and `stored −= decay` (f32, unbounded).
   - Radius `r = (min(W,H)·v) >> 8`; colour: each non-zero channel `c` of the ray colour becomes
     `c − 180 + 4v`, 255 if ≥ 255, else its low byte (negative values wrap).
   - Stereo (channels > 1): left at `(cx + ftol(fcos(a)·r), cy − ftol(fsin(a)·r))`, then right at angle `−a`
     (below the centre). Mono: `s = ftol(−(fsin(a)·r))`, `x = cx + ftol(fcos(a)·r)`, end points `(x, cy + s)`
     then `(x, cy − s)`. `cx = W/2`, `cy = H/2`; `fsin`/`fcos` are x87 (extended), products rounded to double.
   - Lines (0x4b8d36d0): from the centre to the end point clamped to the surface, a Bresenham variant with error
     terms starting at half the minor/major distance. Dots (0x4b8d332a): the end point itself (unchecked; it is
     always inside).
5. Remember the time stamp; blit the whole surface (0x4b5b4f95).

## Verification

`harness --vis spikes` + `wmpvis-refdiff`: identical frames for the ctor defaults, both presets, mono and stereo,
dots and lines, other decays, repeated time stamps (`--repeat-every`), sizes 333×77 … 1280×720 and 481×900, real and
uniformly random waveforms. The repeat capture catches flooring the repeated level. Using libm `sin`/`cos`, or an
exact π/256 step, changes no pixel at the tested sizes (the port keeps the x87 model). Not covered: the 8-bit path,
the transparent mode.
