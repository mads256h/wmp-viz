# Reference harness

Runs the **original** WMP9 visualization DLLs under Wine and records what they draw,
deterministically, so the Rust port can be diffed against them pixel for pixel.

```sh
nix develop
harness/run.sh captures/alchemy --vis alchemy --frames 300 --bmp-every 30 --trace-rand --alchemy-check
```

`harness/run.sh` builds `build/harness/harness.exe` (i686 mingw) and runs it from `wmp/`, so the DLLs
are found by name. Run `harness.exe --help`-style usage (any bad flag) for all options.

## How it works
- `LoadLibrary` → `DllGetClassObject(CLSID)` → `CreateInstance(IID_IWMPEffects)`, then
  `GetTitle`, `GetPresetCount`/`GetPresetTitle`, `MediaInfo(2, 44100, …)`, optional `SetCurrentPreset`.
- Each frame: fill a `TimedLevel` (`state = play`), call `IWMPEffects::Render(levels, hdc, rect)` into a
  top-down 32-bit DIB section, and dump it.
- **Determinism:** the DLL's import table is patched so that
  - `time()` returns `--seed`. Alchemy does `srand(time(NULL))` in its constructor.
  - `rand`/`srand` are an MSVC-identical LCG that we can log (`--trace-rand` records the caller RVA).
  - `timeGetTime`, `GetTickCount`, `QueryPerformanceCounter/Frequency` and `GetSystemTimeAsFileTime`
    follow a virtual clock that advances `1000/fps` ms per frame.
- Audio input is either synthetic (deterministic tones, kick and noise) or read from `--levels FILE`
  (4096 bytes per frame: `frequency[2][1024]`, then `waveform[2][1024]`). The input actually used is always
  written to `levels.raw`, so the port can be fed exactly the same bytes.

## Output files
| file | content |
|---|---|
| `frames.raw` | `W*H*4` bytes per frame, BGRX, top-down |
| `levels.raw` | the 4096-byte input of every frame |
| `trace.txt` | frame, virtual ms, HRESULT, rand calls (+ surface diff with `--alchemy-check`) |
| `rand.txt` | with `--trace-rand`: `frame rand|srand caller_rva value` |
| `meta.txt` | parameters, hook status, title, presets |
| `frame_NNNNN.bmp` | every `--bmp-every` frames |

## Alchemy notes
- `Render(hdc)` is Alchemy's DirectDraw/GDI path: it renders into `CToleranceSurface`s
  (384×288 XRGB, `VirtualAlloc`'d) and `StretchBlt`s surface 0 to the DC. `--alchemy-check`
  confirms that our DIB is byte-identical to the internal surface. It is, so GDI scaling doesn't affect the capture.
- Real WMP9 normally used Alchemy's **Direct3D** path (`Create` + `RenderWindowed`, if D3D8 + MMX/SSE were
  available and `ForceDDraw` wasn't set). The effects run in software the same way. Whether the D3D path changes
  the surface size is still to be checked (`CToleranceVis::AllocateD3D`).
- The CPU-dependent MMX paths are what runs here (`CheckForMMXandSSE` uses `cpuid`).

## Fidelity caveats
- The DLL's msvcrt imports (`pow`, `acos`, `floor`, `_ftol`, …) resolve to **Wine's msvcrt**, not XP's.
  Results within the last bit can differ from real XP. For a fully faithful reference, copy
  `msvcrt.dll` from the same XP install into `wmp/` and run with `WINEDLLOVERRIDES=msvcrt=n`.

## wmp.dll visualizations (not working yet)
`wmp.dll`'s `DllGetClassObject` returns `CLASS_E_CLASSNOTAVAILABLE` (0x80040111) for every built-in
visualization CLSID. WMP9's registry script (REGISTRY #223) even deletes their COM registrations.
The player creates them through an internal factory, so supporting them in the harness means first finding
that factory in `wmp.dll` (start from xrefs to the CLSID constants), then calling it directly.
The table in `harness.c` already has their CLSIDs.
