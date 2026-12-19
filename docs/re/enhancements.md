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
| String table names **"Linear Shift" (105)**, **"Stretch Shift" (106)**, **"Shift O' Scope" (109)**, **"Funktional" (110)** | `mpvis.dll` string table | names for the Shift sub-effects (`CTShiftLinear`, `CTShiftStretch`, `CToleranceShiftOScope`, and probably `CTShiftSnafu`); they are used, but only inside Shift | let the user pick a shift style |
| Higher internal resolution | DDraw path fixed at 384×288. The D3D path goes up to 1024² by window size | — | render at the canvas size |

Fill this in for the other effects and visualizations as they are reverse engineered.
