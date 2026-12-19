# Dormant features: candidates for an "enhanced" mode

Things present in the original binaries that the shipped configuration never uses. The faithful port
reproduces the shipped behaviour exactly. These are opt-in ideas for later, and none of them may change
default output.

## Alchemy (mpvis.dll)

| what | evidence | status in binary | enhancement idea |
|---|---|---|---|
| **Blur** effect (`CToleranceBlur`, type 2, weight 1.0, has an MMX path) | registered in `AddEffects`, but no render step selects type 2 | fully implemented, never scheduled | add a type-2 render step |
| **SwitchBlur** (`CToleranceBlurSwitch`, type 2, weight 0.2) | same | fully implemented, never scheduled | same step as Blur |
| Render steps of types **5 and 6** | steps 2, 3, 4 and 6 of "Standard Render Cycle" | no effect has these types, so they select nothing (but still use `rand()`) | assign new effects to these slots |
| **SoftSmear**, **StrongPFunc**, **StrongPush** | names in the profiling-timer table (ids 16, 15, 14) | **no code or PDB symbols**: removed before shipping | reinvent only, nothing to recover |
| Bitmap resource **#206** (64×64) | `AllocateD3D` picks #207–#210 by window size | never used | tiny/low-res mode |
| Fullscreen **resolution scale** toggle 0.75 ↔ 1.0 | debug key `$` (`OnKey`) | reachable only through key messages | expose as a quality setting |
| **Freeze schedule** | debug key Space toggles `rd.frozen` | as above | "hold current look" button |
| **Re-randomize Shift** | debug keys `m` / `M` | as above | "next look" button |
| **Freeze frame** / stats overlay | debug keys `l` / `i` | as above | pause button / debug HUD |
| `CMusicalChangeDetector` | `NextSample` discards its result | dead computation | detect song or section changes and start a new render cycle |
| String table names **"Linear Shift" (105)**, **"Stretch Shift" (106)**, **"Shift O' Scope" (109)**, **"Funktional" (110)** | `mpvis.dll` string table | names for the Shift sub-effects (`CTShiftLinear` 0x69, `CTShiftStretch` 0x6a, `CToleranceShiftOScope` 0x6d; `CTShiftSnafu` uses 0x72, so "Funktional" belongs to something else); they are used, but only inside Shift | let the user pick a shift style |
| Shift's **plain path without transitions** | `rd+0x30` makes `PerformShift` use `PerformNonMMXBlurShift` and switches off the 22-step transitions between shift tables | only the constructor writes it (0) | — (documents the flag; port: `RenderData::plain_shift`) |
| Shift **MMX edge artefacts** | `PerformShift`'s first loop never advances its table pointer (rows 0–1 of staging repeat two pixels), the top and bottom rows wrap around and use the centre as the left neighbour, and the last pixel is never written (`docs/re/alchemy-shift.md`) | what everyone saw, since every WMP9 machine had MMX | a "clean edges" option |
| Shift sub-effect **fallback** coordinates (`CToleranceShiftEffect` +0x4c/+0x50) | used for out-of-range results when `+0x4a` is clear | always (0, 0), so out-of-range pixels read from the top-left corner | — |
| **WonderWave's waveform** | `NormalRender` passes `ftol(amplitude) * height` with amplitude in 0.1..0.425, so the amplitude is always 0 and the "waves" are straight lines (`docs/re/alchemy-wonderwave.md`) | bug: the shape code (`CTLevelScale` windows, mirroring) is fully implemented but has no effect | `ftol(amplitude * height)`: real waveforms |
| `CTWaveformRender` smooth segment colours (+0x89) | `OnStartWaveformLine` fades the colour along each segment when set | never set | smoother colour gradients |
| AtomBalls' **second target size** (+0xd8) and **spring mass** (+0x148) | Randomize draws a second size (1 in 15 differs from the first) and sets mass 1.0 | never read; mass is always 1 | let the size spring pull towards a second target, vary the mass |
| AtomBalls' **re-placement** on resize | SizeChange re-places the ball at random when it is outside the screen | unreachable: `SetBounceRect` has already moved it inside | — |
| **BassBounce's zoom** | writes a zoom rectangle that shrinks on strong beats (RenderData +0x48) | only the DirectDraw presenter reads it, and nothing calls that, so it has no effect | zoom the presented picture with `RenderData::zoom_rect`: the bass bounce as designed |
| Higher internal resolution | DDraw path fixed at 384×288. The D3D path goes up to 1024² by window size | — | render at the canvas size |

Fill this in for the other effects and visualizations as they are reverse engineered.
