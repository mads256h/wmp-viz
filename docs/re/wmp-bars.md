# Bars and Waves (wmp.dll)

Work in progress. `wmp.dll` 9.00.00.4503, base 0x4b5b0000, no PDB, BBT-optimized (see `wmp-spectrum.md`).
Offsets below are from the **`IWMPEffects` interface pointer** (object + 0x10) unless marked "obj".

## Creation

ATL object map entry (table 0x4b9b1b98): CLSID `{48501FF0-F6A9-11D2-9435-00A0C92A2F2D}`, `CreateInstance`
0x4b8cb3ea → 0x4b8cb3c2 (no aggregation) → 0x4b8cb366: `new(0x2b670)`, ctor 0x4b8cb332, QI.
`UpdateRegistry` 0x4b60f99d (registers "Bars").

Ctor 0x4b8cb332 → base ctor 0x4b8cb0f2. Vtables: obj+0 0x4b5bf7f8 (a property interface with many setters,
used by `SetCurrentPreset` through `this − 0x10`), obj+4 0x4b5df61c, obj+0x10 0x4b5b9ff8 (`IWMPEffects`).

## `IWMPEffects` (vtable 0x4b5b9ff8)

| method | address | |
|---|---|---|
| Render | 0x4b8ca1df | see below |
| MediaInfo | 0x4b8c936a | stores `lChannelCount` at +0x56c |
| GetCapabilities | 0x4b5ba035 | 0 |
| GetTitle | 0x4b8c9386 | |
| GetPresetTitle | 0x4b8c93a3 | |
| GetPresetCount | 0x4b82ae88 | 4 |
| SetCurrentPreset | 0x4b8ca483 | 0..3, else `E_INVALIDARG` |
| GetCurrentPreset | 0x4b8c93f0 | |
| DisplayPropertyPage, GoFullscreen, RenderFullScreen | 0x4b610dfd | `E_NOTIMPL` |

Capabilities 0, so the host passes spectrum **B** (`wmp-spectrum.md`).

## Presets (`SetCurrentPreset`, stores the index at +0xa5bc)

Each preset sets three colours (+0x588 background, +0x590, +0x598; a byte beside each, `& 0x1e | 0x20`, flags
whether the colour is fixed or derived through 0x4b662af5), clears the per-bar state (+0x5a8, 0x4000 bytes;
+0x45a8, 0x6000 bytes) and calls property setters on `this − 0x10` (vtable offsets):

| preset | name | colours (+0x588, +0x590, +0x598) | setters |
|---|---|---|---|
| 0 | Bars | 0, 0x20b000, 0xff2020 | +0x90(0), +0x78(5), +0x50(4.0f), +0x30(4), +0x20(1), +0x70(1) |
| 1 | Ocean Mist | 0, 0xff0000, 0xffffff | +0x78(0), +0x50(4.0f), +0x90(4), +0x88(20), +0x20(2), +0x70(0) |
| 2 | Fire Storm | 0, 0xa5ff, 0xff | +0x78(0), +0x50(4.0f), +0x90(1), +0x88(15), +0x20(2), +0x70(0) |
| 3 | Scope | 0, 0xa0ffa0, — | +0x90(0), +0x20(3), +0x70(0) |

(Colours are COLORREF, 0x00BBGGRR.) Then 0x4b8c97ac (reset peak state) and 0x4b8c96b3 (build 16-step colour ramps).
The setter at +0x20 picks the render mode (+0x580).

## Render (0x4b8ca1df)

1. Size from the RECT (+0x548, +0x54c). State 0 (stopped): fill the RECT with the background colour and return.
2. Skip drawing (just present again) when paused, or when the levels' timestamp equals the last one (+0xa5b0).
3. Surface: `GetDeviceCaps(hdc, BITSPIXEL)` (at least 8) at +0x550. On first use or a size/depth change:
   create a w×h surface of that depth (0x4b71ab52), clear it, reset state (0x4b8c97ac, 0x4b8c96b3, 0x4b8c9135),
   fill with the background (0x4b8dde6e).
4. 0x4b8c9a1c: per-frame background handling (fade or clear by mode +0x594).
5. By mode (+0x580): 0 → bars(levels, 20, 1.3f); 1 → bars(levels, 50, 1.09f); 2 → bars(levels, 1024, 0);
   3 → 0x4b8c94b9 (scope: lines through the waveform); 4 → 0x4b8c9419 (dots).
6. Present: blit the surface to the DC (0x4b8dcd55).

### Bars (0x4b8c9cad)
Bar width from the surface width, the count and the gap (+0x5b0): `w = (W − (n − 1)·gap)/n`, at least 1 (or
+0x578 if set). The bar count shrinks to fit. Levels per bar from 0x4b8c9b3b (spectrum → n values). Per bar:
`h = ftol(...)`, and if positive **`h += rand()·20/0x7fff − 10`** (jitter, msvcrt `rand`), the max of both
channels when stereo (+0x57c > 1). Then the bar (0x4b8c985b) and, if +0x588 (obj) is set, its peak (0x4b8c92a0,
0x4b8c9942).

## Shared drawing library

The surface helpers are not Bars-specific and are probably shared with Spikes and Particle:
0x4b71ab52 (create), 0x4b718621 (clear/fill), 0x4b8dde6e (fill with colour), 0x4b8dcfb2 (COLORREF → pixel),
0x4b8dd11e (line), 0x4b8ddcf2 (pixel), 0x4b8dcd55 (blit to DC). Their pixel formats follow the DC depth; the
harness's DC depth has to be pinned and recorded.

## To do

The setters on the property interface; 0x4b8c9b3b (spectrum → bars), 0x4b8c9217/0x4b8c92a0 (bar and peak
values), 0x4b8c985b/0x4b8c9942 (drawing), 0x4b8c9a1c's fade modes, 0x4b8c96b3's colour ramps (0x4b8c9629), the
scope and dot modes' `ftol` expressions, and the drawing library.
