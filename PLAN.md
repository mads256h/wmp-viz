# WMP9 Visualizations → Rust/WASM: Plan

## 1. What we actually have

| File | What it is | Relevant? |
|---|---|---|
| `wmp/mpvis.dll` (v9.00.00.4503, 368 KB, x86 PE, ~285 KB code) | **Alchemy** visualization (internal codename **"Tolerance"**), CLSID `{0AA02E8D-F851-4CB0-9F64-BBA9BE7A983D}` | **Yes, primary target** |
| `wmplayer.exe`, `wmpns.dll`, `wmpband.dll`, `np*.dll`, `custsat.dll`, `migrate.exe`, `setup_wm.exe` | Player shell, plugins, DRM, setup | No (except to see how the host calls `IWMPEffects`) |
| `wmp/wmp.dll` (v9.00.00.4503, 4.8 MB) | Player core. **Contains every other built-in visualization** (table below) | **Yes** |
| `wmp/wmploc.dll` | Localized resources: visualization and preset display names (string IDs 1563–1565, 5500–5539) | Names only |
| other `wmp*.dll`, `wmplayer.exe`, `np*.dll`, … | Player shell, plugins, DRM, setup | No (except to see how the host calls `IWMPEffects`) |
| `wmp/Visualizations/` | empty | n/a |

### Visualizations registered by wmp.dll (from its REGISTRY resources)

| Collection | Registry key | CLSID | Presets (wmploc strings) |
|---|---|---|---|
| Bars and Waves | `Bars` | `{48501FF0-F6A9-11D2-9435-00A0C92A2F2D}` | Bars, Ocean Mist, Fire Storm, Scope |
| Spikes | `Spikes` | `{4B657E70-08EF-11D3-9447-00A0C92A2F2D}` | Spike, Amoeba |
| Particle | `Dotplane` | `{61180810-EF20-11D2-9431-00A0C92A2F2D}` | Particle, Rotating Particle |
| Ambience | `Ambience` | `{9CA6AD35-A548-4c7b-8E0A-EF29748FAA16}` | Random, Swirl, Warp, Anon, Falloff, Water, Bubble, Dizzy, Windmill, Niagara, Blender, X Marks the Spot, Thingus, Down the Drain |
| Plenoptic | `Plenoptic` | `{607C27E9-AB27-11d3-A116-A0EA50C10801}` | Random, Smokey Circles, Smokey Lines, Vox, Flame, Fountain, Spyro |
| Battery | `Battery` | `{8D2A317B-D98B-4efa-89D6-E49F0ACF98A1}` | Randomization + presets from **`BatteryPresets.bpx`** (`Software\Microsoft\MediaPlayer\Battery\Presets`) |
| Alchemy | `Alchemy` | `{0AA02E8D-F851-4CB0-9F64-BBA9BE7A983D}` | (in mpvis.dll, see below) |

Notes:
- "Musical Colors" doesn't appear in any of these files. It may have been dropped before WMP9.
- **Battery presets** are read from `BatteryPresets.bpx`, which is **not here**. It is probably in
  `C:\Program Files\Windows Media Player\Visualizations\` (our copy of that folder is empty) or in the user profile.
  **The user couldn't find it, so only Battery's randomizer will be ported.** The preset file format can still be
  reverse engineered from the loader code so that user `.bpx` files would load later.
- `wmp.dll` is large, so the visualization code has to be located first: start from the CLSIDs → the ATL object
  map → class factories → `IWMPEffects` vtables.

Order of work: Alchemy first (small, self-contained DLL, assert strings left in), then the wmp.dll
visualizations, simplest first: Bars and Waves → Spikes → Particle → Plenoptic → Ambience → Battery.

### Findings from a first look at mpvis.dll
- It is a COM in-proc server (ATL) that implements `IWMPEffects` plus a private `IToleranceVis`.
- **Assert strings were left in the binary.** They give member names (`m_pSurface`, `m_rgwMultiplicationTable`,
  `m_nTransitionFrameCount`, …), and they will be the main anchors for naming things in the decompiler.
- Renderers: software surface → GDI `StretchBlt`, DirectDraw (`DDraw Flip/Render`), and Direct3D 8
  (`D3DStretchBlit`, loaded dynamically). The **core is a software framebuffer renderer.** That suits
  WASM well: we render into a byte buffer and present it with a canvas or a WebGL texture.
- **Effects** (string table): Blur, SwitchBlur, Shift, Linear Shift, Stretch Shift, SuperStar, WonderWave,
  Shift O' Scope, Funktional, Bass Bounce, Random. Internally also `StrongAtomBalls`, `SoftSmear`,
  `StrongPFunc`, `StrongPush`, `StrongWonderWave`, `StrongSuperStar`, `ShiftBackgroundBuild`, `ShiftMoveBits`.
- **Render cycles** ("Standard Render Cycle") chain effects together, with transitions
  (`TransitionMode`, `TransitionTime`).
- **Effect parameters are named strings** (Rotation, SinLoops, SinShake, FlowPoint, SpinFactor,
  OceanFactor, BassFlex, BassJump, Ball1/2 Radius, ScaleMode, CrossMode, Mirrored, …). This looks like a
  property bag/preset system, which tells us how the Rust structs should look.
- Registry settings under `Software\Microsoft\MediaPlayer\Tolerance` (`ForceDDraw`, `Mode`, `Fade`, …).
- 5 embedded 8-bit RLE bitmaps (IDs 206–210, 64² → 1024²). These are probably the same texture or mask
  stored at several resolutions. Still to identify.
- libjpeg/libpng strings come from a **statically linked D3DX** (texture loading, DXT codecs). This is not Alchemy code and can be ignored.
- Uses `msvcrt` (so `rand()` is the MSVC LCG, which we can reproduce exactly) and `WINMM` (timing).
- **`mpvis.pdb` was downloaded from Microsoft's symbol server** (RSDS GUID `316330B5-B964-45F7-B02C-09E368A4D3D3`, age 2).
  It has public symbols only (no types or locals), but every function and vtable has its real name.
  `tools/pdb2names.py` turns it into `docs/re/mpvis_symbols.tsv`. The class list:
  `CToleranceVis` (COM object, render loop), `CToleranceEffects` / `CToleranceRenderCycle` / `CToleranceRenderStep`
  (effect sequencing), `CToleranceRenderEffect` (effect base: `_GetParamEntries`, `Randomize`, `NormalRender`,
  `OnSetParams`, `SizeChange`), `CToleranceRenderData` (frame data, `SetLevels`, `Swap`), `CTLevelScale`,
  `CTWaveformRender`, `CToleranceBlur`/`BlurSwitch`, `CToleranceShift`/`ShiftData`/`ShiftEffect`/`ShiftOScope`
  (displacement tables: `BuildMultiplicationTables`, `PerformShift`), `CTRenderSuperStar`, `CTRenderWonderWave`,
  `CTStrongRenderAtomBalls`, `CTRenderBassBounce`, `CToleranceSurface`, `CToleranceTimer`.
  Several effects have both an MMX and a non-MMX path (`CToleranceBlur::MMXRender`/`NormalRender`,
  `PerformNonMMXBlurShift`). They do **not** always give the same output (Shift's MMX path has edge quirks),
  so the port implements both, and the harness captures either (`--cpu sse|mmx|nommx`).
- **`wmp.pdb` is not on the symbol server** (404 for every common variant). The wmp.dll visualizations have to be
  reverse engineered without symbols.

## 2. Tooling (phase 0)

1. ✅ **Decompiler:** `jdk25` + `JAVA_HOME` in `flake.nix`. REA's Ghidra provider works.
   `REA_GHIDRA_CHECKPOINT_DIR=.rea/ghidra` keeps renames and comments between sessions.
2. ✅ `mpvis.pdb` fetched into `symbols/` (gitignored); its symbols are applied in Ghidra. `wmp.pdb` is unavailable.
3. Add Rust: `rust-overlay` or fenix with the `wasm32-unknown-unknown` target, `wasm-bindgen-cli`, `wasm-pack` or `trunk`,
   and `binaryen` (wasm-opt).
4. **Reference harness:** ✅ the tools are in the flake (`wineWow64Packages.stable` = Wine 11, and `i686-w64-mingw32-gcc`).
   A smoke test loads `mpvis.dll` under Wine at its preferred base 0x4b0d0000 and creates the Alchemy COM
   object without errors. Still to do: build a small C program that loads
   `mpvis.dll`, gets the class object via `DllGetClassObject`, and drives `IWMPEffects::Render(TimedLevel*, HDC, RECT*)`
   into a memory DC with **deterministic audio input and a fixed `srand` seed**. It dumps frames as PNG/raw.
   This gives us ground truth to pixel-diff against, so we are not porting blind.
   (The windowed `Render(HDC)` path should use only GDI, so it should work under Wine. DDraw/D3D are only
   needed for fullscreen, and we don't need those paths.)

## 3. Reverse engineering (phase 1)

Work top-down. Write findings to `docs/re/` as we go: one markdown file per class, with addresses.

1. **COM shell:** `DllGetClassObject`, the vtables for `IWMPEffects`/`IWMPEffects2`, and `IToleranceVis`. Find
   `Render`, `RenderFullScreen`, `SetCurrentPreset`, `GetPresetCount`, `MediaInfo`.
2. **`CToleranceVis` main loop:** surface allocation, per-frame order (effects → palette/colour → blit),
   frame timing, the fade logic.
3. **Surface model:** pixel format (8-bit indexed with a palette, or 32-bit?), dimensions (the "multiple of four"
   assert), and how it is scaled to the window.
4. **Effect framework:** the base class vtable, the parameter system (how named params get values: random
   ranges? the registry?), how render cycles pick and sequence effects, transition modes, the "Random" mode.
5. **Each effect:** decompile and document the algorithm and its constants. Order: Blur → Shift family
   (lookup/displacement tables, `m_rgwMultiplicationTable`) → SuperStar/WonderWave → Scope → Funktional →
   Bass Bounce → the Strong*/AtomBalls variants.
6. **Audio input usage:** which parts of `TimedLevel` each effect reads (frequency vs waveform, which channel,
   bass bands, beat detection).
7. **Bitmaps 206–210:** how they are used.

Floating-point note (measured with the harness): the x87 control word must be `0x027F` (53-bit precision).
At 53-bit precision x87 arithmetic matches IEEE `f64` almost everywhere, so Rust `f64` is the model. Open question: whether the
D3D path ran at 24-bit precision (no `D3DCREATE_FPU_PRESERVE`). Wine's and XP's msvcrt maths gave identical frames.
Original note: MSVC 2002-era x87 code. Because the target is pixel-exact, every float→int conversion,
the order of operations, and the precision (x87 80-bit intermediates vs `f32` stores) must be mirrored
exactly. `sin`/`cos`/`sqrt` from msvcrt or x87 instructions may need bit-exact software implementations
in Rust (x87 `fsin` results differ from libm). The harness diff is the judge.

## 4. Rust architecture (phase 2+)

```
crates/
  wmpvis-core/      # no_std + alloc, pure and deterministic, no platform deps
    audio.rs        # TimedLevel equivalent: [2][1024] freq u8, [2][1024] wave u8, state, time
    rng.rs          # bit-exact MSVC rand()/srand()
    surface.rs      # framebuffer + palette → RGBA conversion
    alchemy/        # one module per effect, plus render_cycle.rs, transition.rs, params.rs
  wmpvis-web/       # cdylib with a plain C ABI over linear memory (no wasm-bindgen, no deps)
  wmpvis-native/    # (deferred) desktop viewer
  wmpvis-refdiff/   # CLI that runs core on a harness capture's levels.raw and diffs against its frames.raw
harness/            # i686 mingw C harness for the original DLL (runs under Wine)
web/                # small JS/HTML frontend: Web Audio, canvas, fullscreen, preset picker
```

Key design points:
- The core API looks like `IWMPEffects`: `render(&TimedLevel, &mut Surface)`, plus preset selection.
  That keeps it 1:1 with the original and easy to diff.
- **Web audio mapping:** WMP gives 1024 linear FFT bins (u8) and 1024 waveform samples (u8, centred at 128)
  per channel. In the browser, use a `ChannelSplitter` → two `AnalyserNode`s with `fftSize=2048`, then
  `getByteFrequencyData` and `getByteTimeDomainData`. The dB scaling, smoothing and frequency range of WMP's
  bins differ, so this needs a calibration step. We can measure it by feeding known sine waves through
  real WMP, or by finding it in the RE.
- Rendering happens at the original internal resolution and is upscaled on the GPU (WebGL texture), so it stays cheap in WASM.
- No Windows assets in the repo (`wmp/` is already gitignored). If the bitmaps turn out to be needed and
  are procedural (gradients/masks), regenerate them in code. Otherwise load them at runtime from a user-supplied file.

## 5. Milestones

| # | Milestone | Done when |
|---|---|---|
| M0 | Tooling | ✅ Ghidra via REA, ✅ PDBs, ✅ Wine + mingw, ✅ Rust + wasm32 (nixpkgs rustc, lld) |
| M1 | Reference harness | ✅ for Alchemy (`harness/`): deterministic, byte-identical reruns, capture == internal surface. wmp.dll visualizations need their internal factory found first (see `harness/README.md`) |
| M2 | Skeleton | ✅ workspace (`crates/`), web page (`web/`) with live audio, `wmpvis-refdiff`. Desktop app `wmpvis` (`crates/wmpvis-app`: winit + softbuffer + cpal, captures what is playing; Linux/PulseAudio tested, Windows/macOS paths written but untested) |
| M2.5 | RE: Alchemy core | ✅ render pipeline, beat detection, effect registry, render cycle and step scheduling, fade state machine, effect base class: `docs/re/alchemy-core.md`. Unused features: `docs/re/enhancements.md` |
| M3 | Framework port | ✅ surface, RNG, beat detection, effect base, render cycle/step scheduling: **matches the original's rand() trace over 9000 frames** (`crates/wmpvis-core/tests/alchemy_schedule_trace.rs`). ✅ x87 model (`x87.rs`: double-double `fsin`/`fcos`/`fpatan`, `_ftol`, `RoundFloat`) |
| M4 | Effects | Each effect ported and diffed, on both the MMX/SSE and the plain path. ✅ **Shift** with all four shift functions and transitions: pixel-exact (`docs/re/alchemy-shift.md`). ✅ **WonderWave** and the shared waveform helpers (`CTColor`, `CTLevelScale`, `CTLineRender`, `CTWaveformRender`): pixel-exact (`docs/re/alchemy-wonderwave.md`). ✅ **SuperStar** (`docs/re/alchemy-superstar.md`). ✅ **AtomBalls** (`docs/re/alchemy-atomballs.md`). ✅ **BassBounce** (`docs/re/alchemy-bassbounce.md`): invisible in WMP9, but its `rand()` calls matter; full Alchemy without `--effects` now matches. Next: Blur/SwitchBlur (enhanced mode only) |
| M4.5 | Audio analysis | ✅ WMP9's Spectrum Analyzer DMO (wmp.dll) ported bit for bit: `wmpvis_core::sa`, verified frame for frame against the DLL with `harness/run_sa.sh` + `sadiff` over 7 sample rates, mono, 8-bit and many buffer sizes (`docs/re/wmp-spectrum.md`). ✅ Frame selection (`GetTimedLevel`, trimming, latency, host fallback) verified against the DLL with a fake clock. ✅ The host passes `EFFECT_VARIABLEFREQSTEP` as the flag, so Alchemy gets spectrum B. Next: feed the app from it instead of the Web Audio model; the >16-bit (double) path; the player's latency setting (needs a real WMP9) |
| M5 | Random mode + polish | Full Alchemy behaviour, fullscreen web demo |
| M6 | wmp.dll visualizations | ✅ harness creates them through wmp.dll's ATL object map. ✅ **Bars and Waves** pixel-exact (`wmpvis_core::wmp::Bars`, `docs/re/wmp-bars.md`): all presets, all five modes, trails. ✅ **Spikes** pixel-exact (`wmp::Spikes`, `docs/re/wmp-spikes.md`). ✅ **Particle** pixel-exact (`wmp::Particle`, `docs/re/wmp-particle.md`). ✅ **Plenoptic** pixel-exact at its 256×192 internal resolution, all presets and pause/stop (`wmp::Plenoptic`, `docs/re/wmp-plenoptic.md`). ✅ **Ambience** pixel-exact at 256×192, all 14 presets, Random, mono and stop/pause (`wmp::Ambience`, `docs/re/wmp-ambience.md`). Next: Battery (Battery renders black under Wine: ddraw texture creation fails) |

## 6. Decisions
1. All WMP9 visualizations are in scope (wmp.dll provided). `BatteryPresets.bpx` is unavailable, so Battery = randomizer only.
2. **Fidelity: pixel-for-pixel match with the original** (checked with the Wine harness). Enhancements
   (higher resolution, smoothing, …) come later as opt-in options, and never change the default output.
3. PDBs: downloaded from Microsoft's symbol server (mpvis yes, wmp not available).
4. Wine is a dev dependency for the reference harness.

## 7. Open questions for dynamic analysis (real WMP9)
The user has a Windows XP VirtualBox VM. Use it only when static analysis and the Wine harness can't settle a
question (ask the user first, and say what to set up).
1. **Spectrum analyser latency**: does the player core call `IWMPSpectrumAnalyzer::SetLatency` (wmp.dll
   0x4b7e1b4e), and with what value? The DMO's default is 0 and the visualization host never sets it. It shifts
   which frame a render sees by up to 1 s. Breakpoint on 0x4b7e1b4e while playing with a visualization open;
   also note what the clock at DMO +0x1138 reports (`GetTime`/`GetState`). See `docs/re/wmp-spectrum.md`.
2. Whether `CToleranceVis::DoCreateDevice` keeps the FPU at 53 bits under Direct3D 8 (`harness/README.md`).
