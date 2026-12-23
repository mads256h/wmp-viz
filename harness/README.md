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
| `frames.hash` | with `--hash-frames`, instead of `frames.raw`: each frame's 64-bit FNV-1a hash, a hex line each |
| `levels.raw` | the 4096-byte input of every frame |
| `zoom.raw` | Alchemy only: RenderData's RECT at +0x48 per frame (16 bytes), which BassBounce writes and the frames can't show; `wmpvis-refdiff` compares it |
| `trace.txt` | frame, virtual ms, HRESULT, rand calls (+ surface diff with `--alchemy-check`) |
| `rand.txt` | with `--trace-rand`: `frame rand caller_rva value chain` / `frame srand caller_rva seed`. `chain` is up to 8 further return-address RVAs from an EBP walk (`-` if none). Functions without a frame pointer drop out of it |
| `meta.txt` | parameters, hook status, title, presets |
| `frame_NNNNN.bmp` | every `--bmp-every` frames |

## Alchemy notes
- `Render(hdc)` is Alchemy's DirectDraw/GDI path: it renders into `CToleranceSurface`s
  (384×288 XRGB, `VirtualAlloc`'d) and `StretchBlt`s surface 0 to the DC. `--alchemy-check`
  confirms that our DIB is byte-identical to the internal surface. It is, so GDI scaling doesn't affect the capture.
- Real WMP9 normally used Alchemy's **Direct3D** path (`Create` + `RenderWindowed`, if D3D8 + MMX/SSE were
  available and `ForceDDraw` wasn't set). The effects run in software the same way. Whether the D3D path changes
  the surface size is still to be checked (`CToleranceVis::AllocateD3D`).
- **CPU paths:** Alchemy caches `cpuid` in `CToleranceRenderData` (+0x32 MMX, +0x33 SSE), and effects pick
  their MMX/SSE or plain C code from it. `--cpu sse|mmx|nommx` (default `sse`) overwrites both flags after
  `CreateInstance`, so captures don't depend on the host CPU and each path can be captured; `--cpu host`
  keeps what `cpuid` reported. The flags are recorded in `meta.txt` (`cpu_mmx`, `cpu_sse`) and
  `wmpvis-refdiff` sets the same flags in the port. So far the SSE and MMX paths give byte-identical output.
- **Testing one effect:** `--effects 0,3` keeps only those registry indices (`docs/re/alchemy-core.md` §5) by
  giving every other effect an unused type, so no render step selects it. The schedule still draws the same
  `rand()` values. `--paint N` fills all three surfaces with a test pattern before frames 1, 1+N, 1+2N, …, for
  effects that only move pixels (Shift, Blur). Both are recorded in `meta.txt` and mirrored by refdiff:
  ```sh
  harness/run.sh captures/shift --frames 3000 --effects 0 --paint 150 --cpu nommx
  target/release/wmpvis-refdiff captures/shift
  ```

## Fidelity
- **x87 precision is the one setting that matters.** Windows starts threads with control word `0x027F`
  (53-bit precision), which WMP ran with. MinGW's startup switches to `0x037F` (64-bit), which changed
  ~half the frames of a 1800-frame Alchemy run by a few levels. The harness sets `0x027F` before
  loading the DLL (`--fpucw` overrides) and warns if anything changes it.
  *For the port:* x87 with 53-bit precision behaves like IEEE `f64` for nearly all operations, so plain Rust
  `f64` arithmetic is the right model (watch out for `f32` stores and the extended exponent range).
- **XP's C runtime:** if `wmp/msvcrt.dll` (XP SP3, 7.0.2600.5512) exists, `run.sh` binds the DLL's
  `msvcrt.dll` imports to it (`--crt`). The DLL is mapped with `DONT_RESOLVE_DLL_REFERENCES`, its imports are
  resolved by hand, the hooks are applied, and then its `DllMain` is called. Wine's own DLLs keep Wine's
  msvcrt, because swapping it process-wide breaks Wine. XP's msvcrt refuses to initialise unless the OS
  reports NT 5.1, so `run.sh` sets `harness.exe`'s Wine version to `winxp`.
  With the FPU pinned, Wine's and XP's msvcrt gave **identical** output over 1800 frames (seed 777), so
  `pow`/`acos`/`floor`/`_ftol` agree here. Set `WMPVIZ_WINE_CRT=1` to use Wine's.
  `WMPVIZ_CRT_BUILTIN=fn1,fn2` binds individual functions back to Wine's msvcrt, to bisect differences.
- Real WMP9 usually ran Alchemy through **Direct3D 8**. D3D8 switches the FPU to 24-bit precision unless
  the device is created with `D3DCREATE_FPU_PRESERVE`. `CToleranceVis::DoCreateDevice` (0x4b0da5fa) passes
  behaviour flags `0x22` (software vertex processing | FPU_PRESERVE), so D3D Alchemy ran at 53 bits too.
- **Stretching:** a visualization that draws at its own size into a window of another size (Battery's
  Present; Alchemy's GDI path) calls `StretchBlt` with `COLORONCOLOR`. XP's and Wine's GDI pick different
  source pixels, so under Wine the harness replaces the DLL's `StretchBlt` with XP's rule (`hook
  gdi32.dll!StretchBlt` in `meta.txt`; measured with `stretch_probe.exe`, see `wmpvis_core::gdi`). On XP
  itself the hook stays off. `wmpvis-refdiff` stretches the port's picture the same way.
- **Memory:** Battery's Randomization blends between movements only on a machine with 500 MB of RAM or
  more (`docs/re/wmp-battery.md`). `meta.txt` records `mem_total_phys`/`mem_avail_phys`, and
  `wmpvis-refdiff` gives the port the same.

## On a real Windows XP

`harness/xp_check.py` replays captures in a VirtualBox XP (with Guest Additions) against the real
`mpvis.dll`, `wmp.dll`, C runtime, GDI and DirectDraw, and compares them frame by frame:

```sh
make -C harness
python3 harness/xp_check.py captures/full-3 captures/bat-p0 ...   # --vm, --user, --password, --max-frames
```

Each run gets the capture's options (from `meta.txt`) and its exact input (`levels.raw`); the VM writes a
hash per frame (`harness.exe --hash-frames`), compared with the capture's frames (hashed by
`fnvframes.c`). Results go to `captures/xp/NAME/`. A blank-password account needs
`HKLM\SYSTEM\CurrentControlSet\Control\Lsa\limitblankpassworduse` = 0 for VirtualBox to log on with it.
Nothing plays: the harness feeds levels. Last run (1 GB VM): **all 182 captures, 128 894 frames,
identical**, so Wine + the port match XP. With 192 MB, Battery's Randomization captures differ as expected
(no transitions), and the port with that memory matches XP again.

`stretch_probe.exe SW SH DW DH ...` prints which source pixel `StretchBlt` (`COLORONCOLOR`) copies to each
destination pixel, for 32- and 8-bit sources.

`wmpdbg.exe OUT.txt SECONDS WMPLAYER.EXE FILE` runs the real player under a small debugger for that long and logs
what it does with the Spectrum Analyzer DMO: latency set/get calls, the clock and the frame list at every
`GetTimedLevel`, and every `ProcessInput` (`docs/re/wmp-spectrum.md`, "In a real WMP9"). It plays the file, so
mute the VM's audio output first.

## Audio analysis (wmp.dll's Spectrum Analyzer DMO)

`sa_harness.exe` pushes PCM through the player's own analysis and dumps every frame it makes, so
`wmpvis_core::sa` can be compared byte for byte (`docs/re/wmp-spectrum.md`).

**Everything at once:** `harness/sa_suite.sh` builds a standard suite of 30 cases in `captures/sa-suite`
(7 sample rates, mono, 8-bit, 9 buffer-size patterns, 7 clock scripts, 4 live-host scripts) and compares each.
It takes a few seconds; the exit status is non-zero if anything differs. `harness/sa_suite.sh --existing`
only re-compares every `captures/sa-*/` capture already made, for instance after changing the port.

The pieces, by hand:

```sh
target/release/sadiff gen mix /tmp/mix.pcm --seconds 12            # or noise, sweep, tones, music, ...
harness/run_sa.sh captures/sa-mix /tmp/mix.pcm --rate 44100 --chunk 17640
target/release/sadiff captures/sa-mix
```

`--chunk` is the input buffer size in bytes (default 100 ms); a comma-separated list is cycled through.
Buffer sizes change how the DMO frames the audio, so test a few. The capture holds `meta.txt`, a copy of the
input as `input.pcm`, and `sa.raw`: per frame an int64 timestamp, then spectrum A, waveform and spectrum B,
each 2 × 1024 bytes. `SA_DEBUG=1` prints the DMO's state after each buffer.

Clock mode checks which frame `GetTimedLevel` hands out over a simulated playback (pauses, seeks, latency):

```sh
target/release/sadiff gen-events captures/sa-ev --seconds 30 --seed 1   # writes captures/sa-ev/events.txt
harness/run_sa.sh captures/sa-ev /tmp/mix.pcm                           # sees events.txt, writes gtl.raw
target/release/sadiff captures/sa-ev
```

The script format is documented at the top of `sa_harness.c`; scripts can also be written by hand.

Live mode checks the app's host, `wmpvis_core::live::LiveAnalyzer`, end to end. The script is what that host
does (one-hop buffers as audio arrives in real time, none while paused, the clock at the newest window, renders
at ~30 fps in every state with both spectrum flags). `sadiff` then feeds the audio through `LiveAnalyzer`
itself, as floats in uneven pieces like a sound server's, ignoring the script's clock. It compares what the
visualization gets: the DLL's results through WMP's host fallback (silence when stopped or empty) against
`LiveAnalyzer::levels`:

```sh
target/release/sadiff gen mix /tmp/mix.pcm --seconds 20
target/release/sadiff gen-live captures/sa-live --seconds 20 --seed 1   # prints the run_sa.sh line (one-hop --chunk)
harness/run_sa.sh captures/sa-live /tmp/mix.pcm --rate 44100 --chunk 5880
target/release/sadiff captures/sa-live
```

A capture that produced no frames or calls counts as a failure.

## wmp.dll visualizations
`wmp.dll`'s `DllGetClassObject` returns `CLASS_E_CLASSNOTAVAILABLE` (0x80040111) for every built-in
visualization CLSID (WMP9's registry script even deletes their COM registrations). The player uses its ATL
object map instead: a table at 0x4b9b1b98 of `{CLSID *, CreateInstance, UpdateRegistry}` entries. The harness
calls the `CreateInstance` entry directly (`creator` in its `KnownVis` table), and loads `wmp.dll` by full path,
because by bare name Wine hands out its builtin `wmp.dll`.

| vis | creator | status under Wine |
|---|---|---|
| bars | 0x4b8cb3ea | renders; ported and pixel-exact (`docs/re/wmp-bars.md`) |
| spikes | 0x4b8d45a7 | renders; ported and pixel-exact (`docs/re/wmp-spikes.md`) |
| particle | 0x4b8cd670 | renders; ported and pixel-exact (`docs/re/wmp-particle.md`) |
| ambience | 0x4b63aa69 | renders |
| plenoptic | 0x4b8ced34 | ported; capture at 256x192 (its internal resolution) |
| battery | 0x4b8bf269 | black: Wine's ddraw fails to create a texture (`SetSurfaceDesc`) |

These options help with them (`--set` only where the object layout is known; the others work for every visualization):

- `--set OFF=VAL[,OFF=VAL..]` (Bars, Spikes, Particle) calls the property interface's (object + 0) method at vtable offset `OFF` with the
  32-bit `VAL` (float setters take the float's bits, e.g. `0x3fc00000` for 1.5) after `--preset`. Each call is
  logged in `meta.txt` as `set[0xOFF]=0xVAL -> 0xHRESULT`; `wmpvis-refdiff` replays them.
- `--channels N` is what `MediaInfo` reports (default 2; `--channels 1` exercises mono paths).
- `--states F:S[,F:S..]` passes play state S (0 stopped, 1 paused, 2 playing) from frame F on, to test the
  paused and stopped paths; refdiff reads it from `meta.txt`.
- `--resolution F:R[,F:R..]` (Battery only) calls its `SetResolution(R)` (0 256×192, 1 384×288, 2 512×384)
  before frame F, after any switch for that frame. Give `--size` the resolution's size; refdiff skips frames
  rendered at another size. The harness deletes Battery's `Resolution` registry value first, so every run
  starts at 384×288.
- `--switch F:P[,F:P..]` calls `SetCurrentPreset(P)` before rendering frame F (Battery's switches between
  Randomization and the stock presets); refdiff replays it from `meta.txt`.
- Battery's stock presets come from the registry: run `harness/import-battery-presets.sh` once in the prefix you
  capture with (`nix develop` sets `WINEPREFIX` to the repo's `.wine`; a plain shell uses `~/.wine`). Without
  them `meta.txt` shows `preset_count=1` and `SetCurrentPreset` fails for every stock preset.
- `--repeat-every N` repeats the previous frame's time stamp every Nth frame, which the wmp.dll effects treat as
  "nothing new" (Bars skips drawing, Spikes redraws from stored levels).
- `--peek OFF:LEN[,..]` appends those bytes of the effect object (offsets from the `IWMPEffects` pointer) to
  `peek.raw` after every frame, to compare internal state such as Bars' band edges.

Example: Bars and Waves' dot mode with real levels (spectrum B and waveform taken from a `sadiff` capture):

```sh
harness/run.sh captures/bars-dots --vis bars --set 0x20=4 --levels Z:$PWD/captures/levels/sa-mix-1-B.raw --frames 360
target/release/wmpvis-refdiff captures/bars-dots
```
