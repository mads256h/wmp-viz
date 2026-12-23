# WMP9 audio analysis: the Spectrum Analyzer DMO (wmp.dll)

Ported bit for bit as `wmpvis_core::sa` (16- and 8-bit PCM, 1–2 channels), verified against the DLL with
`harness/run_sa.sh` + `sadiff` (see "Harness"). `wmpvis_core::live` feeds it captured audio for the native app
(see "Live hosts"). `wmp.dll` 9.00.00.4503, image base 0x4b5b0000, no PDB, BBT-optimized: functions are split into
hot and cold blocks scattered over `.text`, so follow jumps rather than reading linearly. Addresses are VAs.

## How the player gets its `TimedLevel`

The audio passes through an in-place DirectX Media Object, **"WMPlayer Spectrum Analyzer DMO"**:
- CLSID `e8c2ee14-caa0-11d2-b3fc-00c04f6ea46a`;
- interface `IWMPSpectrumAnalyzer` `e8c2ee1c-caa0-11d2-b3fc-00c04f6ea46a` (MIDL proxy info at 0x4b5f53a0).

The DMO analyses the audio as it passes and keeps a list of finished frames. The visualization host asks it for
the frame matching the current playback time. `DllGetClassObject` refuses this CLSID (`CLASS_E_CLASSNOTAVAILABLE`), like
the visualizations, but the internal creator works under Wine. See "Harness" below.

### Object (0x1140 bytes, creator 0x4b647e9b, ctor 0x4b649067)

Creator `HRESULT __stdcall (IUnknown *outer, REFIID, void **)`: no aggregation, `new(0x1140)`, ctor, vtables,
module lock count++, QI. ATL interface map at 0x4b6a2098, `_InternalQueryInterface` 0x4b6a207a.

| offset | |
|---|---|
| +0x00 | `IMediaObject` vtable 0x4b5cf670 |
| +0x20 | `IWMPSpectrumAnalyzer` vtable 0x4b5c0c80 |
| +0x24, +0x28 | interfaces `f1392a70-024c-42bb-a998-73dfdfe7d5a7`, `f84ccf6e-b602-4d99-b385-a04f942594ae` (unknown) |
| +0x2c | byte: bypass. Set at creation; while set, `ProcessOutput` only copies. Cleared by `IWMPSpectrumAnalyzer` method 6 |
| +0x38 | int64 latency, 100 ns units (`IWMPSpectrumAnalyzer` +0x18) |
| +0x58, +0x5c | finished-frame list head, tail (link at frame +0x1818) |
| +0x60 | free-frame list |
| +0x64 | FFT object |
| +0xa0, +0xa4 | per-channel sample window, 2048 × 4 bytes |
| +0xa8 | samples in the window |
| +0xac | per-channel waveform bytes, 2 × 0x800 |
| +0x10b8 | FFT output buffer, 2048 floats, halfcomplex: `re[k] = b[k]`, `im[k] = b[2048−k]` |
| +0x10c0 | byte: `wBitsPerSample > 16` (set by SetInputType 0x4b642cd7): use the double-precision buffers |
| +0x10c8 | int64 running timestamp |
| +0x10d8.. | pending input buffer (`ProcessInput`), its flags/timestamps |
| +0x1134 | `WAVEFORMATEX *` (input type) |
| +0x1138 | clock interface (`IWMPSpectrumAnalyzer` +0x1118) |

`IMediaObject`: ProcessInput 0x4b5d0092 stores the buffer; ProcessOutput 0x4b5cfeee copies it to the output and,
for 16-bit (or wider) audio, analyses it with 0x4b722984. 8-bit audio takes 0x4b7321c1 (not decoded).

### `IWMPSpectrumAnalyzer` (methods take the +0x20 interface pointer as `this`)

| # | address | |
|---|---|---|
| 0 | 0x4b723391 | `GetTimedLevel(BOOL flag, TimedLevel *)`, see "Frame selection" |
| 1 | 0x4b7e1b4e | set latency, ms: rejects values outside 0..1000 (`E_INVALIDARG`), else latency = ms·10⁴ |
| 2 | 0x4b7e1b15 | get latency, ms |
| 3 | 0x4b7e1ba5 | get the byte at +0xc |
| 4 | 0x4b69e5ae | channels |
| 5 | 0x4b69e68f | sample rate |
| 6 | 0x4b69e553 | no arguments: add an analysis user (+0x10). The first call clears the bypass byte (+0xc, i.e. object +0x2c) |

### Framing (0x4b722984)

- hop = `nSamplesPerSec / 30` samples: **30 frames per second**; window **2048** samples per channel.
- `0x4b72286b(ptr, end)` de-interleaves input into the windows (and the waveform bytes); true when full.
- Each full window: take a frame from the free list, stamp it with the running time, and for each channel
  (at most 2) call `0x4b72212c(frame, ch, window)`. Then copy the first 1024 waveform bytes to
  frame +0x800 + ch·0x400, and append the frame to the list.
- Slide both buffers left by the hop (`memmove`); the window keeps `2048 − hop` samples.

Exact state machine (`analyse` in `sa.rs`), with `start` the buffer offset where the current window began:
1. `time = buffer timestamp − count·10⁷/rate` (signed 64-bit, truncating), `count` = samples already in the window.
2. If `pending > 0`: begin reading at `pending` sample frames into the buffer, `time += pending·10⁷/rate`, `pending = 0`.
3. Fill; on each full window: `count = 0`, make the frame, `start += hop`, `time += hop·10⁷/rate`. If `start` is past the
   end of the buffer: `pending = 2048 − hop` and stop (no slide). Otherwise slide, `count = 2048 − hop`, and fill again
   **from `start`**.

Quirks, all reproduced by the port and confirmed with the harness (an index-encoded test signal):
- The refill reads from `start`, not from `start + (2048 − hop)`. Frame 1 holds input 1470…2047 then 1470…2939 again
  (44.1 kHz). From frame 2 on the window is contiguous again, ending at `(k + 1)·hop`.
- The window is multiplied **in place** (see FFT), so the carried-over samples are windowed twice.
- Framing depends on the buffer sizes. With 100 ms buffers (a whole number of hops) frames come every `hop`; with
  250-sample buffers only every 2500 samples. Timestamps also step at every buffer, because of (1).

### Input (0x4b72286b)

Per sample frame and channel (at most 2 channels, `0xfff` guard): `v` = 8-bit `(b − 0x80) × 0x100`, 16-bit the
`short`, wider the top two bytes as a `short`. The window gets `(float)v` (`(double)v` on the >16-bit path). The
waveform byte is the sample's most significant byte, minus 0x80 for 16 bits and up (offset binary).

### FFT (object at DMO+0x64; init 0x4b6410ad, called by AllocateStreamingResources 0x4b64125f with N = 2048)

Object: +0x08 sine table (float), +0x0c window (float), +0x10 double flag, +0x14 N, +0x18 log2 N (+0, +4: the
double versions), critical section at +0x1c.
- Sine table, 2N floats: `t[k] = (float)fsin(π/N · k)` (x87, extended), `t[N−k] = t[k]`, `t[N+k] = t[2N−k] = −t[k]`
  for 1 ≤ k < N/2; `t[0] = t[N] = 0`, `t[N/2] = 1`, `t[3N/2] = −1`.
- Window, **4-term Blackman–Harris** (symmetric): `x = n · (2π/(N−1))`,
  `w[n] = (float)(0.35875 − 0.48829·fcos(x) + 0.14128·fcos(2x) − 0.01168·fcos(3x))`, in x87 extended precision.
  (Constants as the decompiler prints them: check the exact float/double encodings when porting.)
- `0x4b722791(in, out, applyWindow)`: `in[n] *= w[n]` (in place, unrolled ×4), then `0x4b721c7e(in, out, N, log2 N, sin)`:
  a **real-valued split-radix FFT** (Sorensen et al.): bit-reversed copy into `out`, a radix-2 pass, then log2 N − 1
  L-shaped passes with `0.70710677` and the sine table. Output halfcomplex: `re[k] = out[k]`, `im[k] = out[N−k]`.

### Spectrum (0x4b72212c, per channel; Ghidra decompiles it whole)

1. FFT (above) into +0x10b8; on failure the buffer is zeroed.
2. Power, bins 1..1023, in place: `p[k] = (re² + im²) × 2.3841858e−07` (2⁻²², float). `p[0]` and `p[1024]` keep raw values.
3. `skip`: start 1; `f = 0`, step `s = (float)rate × 2⁻¹¹`; an unrolled loop adds `s` to `f` (in an x87 register)
   and counts the bins until `f ≥ 20.0`, at most 0x400. 44.1 kHz → `skip = 2`.
4. **Spectrum B** (frame +0x1018 + ch·0x400, zeroed first): `B[i] = dB(p[skip + 1 + i])` for `i < 0x3ff − skip`.
5. **Spectrum A** (frame + ch·0x400):
   - 44.1 kHz (`|21.533203 − s| ≤ 0.001`): `memmove` p down by `skip` and zero the `skip` floats at the end,
     so `A[j] = dB(p[j + skip])`. At 44.1 kHz A starts at bin 2 and B at bin 3.
   - otherwise: resample to 44.1 kHz bins into +0x10bc (zeroed) and copy back. `ratio = (float)(21.533203125/s)`,
     `rem = 1.0f`, `idx = skip`. For each of 1024 outputs, stopping once `idx ≥ 0x400` at the start of one:
     `acc = 0`, `need = ratio`; repeat `take = min(min(need, rem), 1)`, `acc += take·p[idx]`, `need −= take`,
     `rem −= take`, and when `rem ≤ 0` advance `idx` and set `rem = 1`; until `!(need > 0)`. `acc`, `need`, `rem` stay
     in registers (double); `rem` is stored as a float between outputs. **`idx` is not checked inside an output**, so
     the last outputs read p[1024] (the raw Nyquist real part) and beyond (raw imaginary parts, possibly negative).
   - Then `A[j] = dB(v ≤ 0 ? 1.0 : v)`.

`dB(x) = clamp(mant[(bits >> 12) & 0x7ff] + expo[(bits >> 23) & 0xff], 0, 255)` on the float's bit pattern (sign
ignored); tables at 0x4b9aee18 (2048 ints) and 0x4b9b0e18 (256 ints), static data. Both are exactly, with
`k = 255/80` units per dB and C's `(int)(v + 0.5)` rounding (which rounds negatives toward zero):
`mant[i] = (int)(k·10·log10(1 + i/2048) + 0.5)`, `expo[e] = (int)(k·10·log10(2)·(e − 127) + 0.5)`.
No entry is within 0.0003 of a rounding boundary, so the port computes them. 255 units span **80 dB**; a power of
1.0 (= 2048 of FFT magnitude) is 0.

### Frame selection (ported as `SpectrumAnalyzer::push` / `get_timed_level` / `host_levels`)

The playback clock sits at object +0x1138 (`GetTimedLevel` reaches it as interface +0x1118): vtable +0xc
`GetTime(LONGLONG *)` (100 ns), +0x10 `GetState(LONG *)` (0 stopped, 1 paused, 2 playing). How the player sets
it is not traced (probably through one of the unknown interfaces at +0x24/+0x28); the harness writes the slot.

**Trimming, at the end of every `ProcessOutput`** (inline without a clock, 0x4b722d20 with one):
`now` = `GetTime()`, or 0 without a clock. `discontinuity = last_now > now` (signed 64-bit), then `last_now = now`
(+0x10d0). Then drop head frames (to the free list, 0x4b722dfd) while the list has more than one frame
(0x4b722de6) and `!(frame.time ≥ now + latency && !discontinuity)`. So a backward clock jump drops all but the
newest frame.

**`GetTimedLevel(flag, out)`:**
1. No clock: `out.state = 0`. With a clock, `GetState`: 1 or 2 are copied, 0 gives 0, any other value leaves
   `out.state` as it was. `out.timestamp = 0`. If the state is now 0, return `S_OK` with the levels untouched.
2. `t = GetTime() + latency` (a failing `GetTime` returns its HRESULT).
3. Walk from the head: return the first frame with `t ≤ frame.time`, or the head if it is the only frame;
   drop the others. The returned frame **stays** in the list, so later calls return it again until the clock passes it.
4. Copy: spectra from A (frame +0/+0x400) if `flag`, else B (+0x1018/+0x1418); waveforms +0x800/+0xc00;
   `timestamp = frame.time`. **Mono** (`nChannels < 2`): channel 0 goes into both slots.
5. An empty list returns `E_POINTER` (0x80004003), levels untouched.

### Who asks, and for which spectrum

The visualization host (ctor around 0x4b63bb2d; an `IWMPEffects` pointer at +0x154, an interface at +0x9c whose
render tick is 0x4b72492d, another at +0xf4 that receives the analyser at +0x11c, i.e. object +0x210) calls
`GetTimedLevel(flag = byte at +0x133, &levels)` with a `TimedLevel` on its stack. If the analyser is missing, the
call fails or the state is 0, it passes zero spectra, 0x80 waveforms, state 0 and time 0 instead. Then it calls
the effect's `Render` (vtable +0x4c). 0x4b723379 is a second render path with the same call.

**The flag is `EFFECT_VARIABLEFREQSTEP` itself**: 0x4b63a477 calls `GetCapabilities` and stores `(caps >> 2) & 1` at
+0x133 (the ctor's default is 1; `caps >> 1` and `caps >> 3` go to +0x135 and +0x136). So visualizations **without**
the flag get **spectrum B**, at the audio's own bin spacing (`rate/2048`, from bin 3 at 44.1 kHz), and those with it
get A, resampled to 44.1 kHz spacing. That is the opposite of what the name suggests. **Alchemy (capabilities 0)
gets B.** At 44.1 kHz B is A shifted by one bin; at 48 kHz bin k of B is 23.4·k Hz instead of 21.5·k Hz.

### In a real WMP9

`harness/wmpdbg.c` runs `wmplayer.exe` under a small debugger with breakpoints on the latency setter and getter,
on `GetTimedLevel` just after `GetTime`, and on `ProcessInput`. One run on XP SP3 (a 40 s 44.1 kHz 16-bit stereo
WAV, Battery in Now Playing, 25 s traced: 620 renders, 314 buffers):
- **Latency: 0.** Neither the setter nor the getter is ever called; every `GetTimedLevel` sees latency 0.
- **The clock** (`GetTime`) is the playback position: from 0 at the start of the file, keeping to real time
  within 8 ms. `GetState` was never 0 (every call got as far as `GetTime`).
- **Input** comes 1.1–1.3 s ahead of the clock, with `DMO_INPUT_DATA_BUFFERF_TIME | TIMELENGTH` (flags 6):
  buffers of 100, 100 and 50 ms in turn (from this WAV source), so frames come every hop (333 333) with a 500 001
  step after each 50 ms buffer, as the framing rules above say. The list holds ~35 frames.
- **So each render gets the frame whose window starts 0 to one hop after the sound being heard**: the picture
  leads the sound by about half a window. A live host can only use windows that end at the newest sample (see
  below); a file player could match WMP by delaying its output by one window plus one hop (2048 + rate/30
  samples, 80 ms at 44.1 kHz).
- Renders came every 40 ms (25 fps) for Battery here.

## Live hosts (`wmpvis_core::live`)

A capturing host hears the audio only as it plays, while the DMO saw it ahead of the speakers. `LiveAnalyzer`:
- converts the samples to 16-bit PCM (what decoders handed WMP), 1 or 2 channels as captured;
- passes them in buffers of exactly one hop, a whole number of hops, so a frame comes every hop with a
  contiguous window (as with 100 ms buffers, with less delay);
- sets the clock to the start of the newest complete window, so `GetTimedLevel` returns the newest frame and
  the frame (and its timestamp) holds while no audio arrives;
- passes flag 0 (spectrum B), as WMP's host did for every WMP9 visualization: their capabilities are 0
  (Alchemy, Bars, Spikes, Particle) or 3 (Ambience, Battery, Plenoptic), never `EFFECT_VARIABLEFREQSTEP` (4).

The native app asks the sound server for 44.1 kHz, the rate most music (and so the DMO) ran at, and falls back
to the device's rate. The levels are the DMO's for that audio; they show about a window (46 ms) plus up to a hop
later than in WMP, whose window began at the sound being heard.

## Harness

`harness/sa_harness.c`, run by `harness/run_sa.sh OUTDIR PCM [--rate --channels --bits --chunk A[,B...]]`:
`LoadLibrary` wmp.dll **by full path** (by name, Wine loads its builtin wmp.dll), call the creator 0x4b647e9b,
latency 0 (method 1), method 6 to clear the bypass, `SetInputType`/`SetOutputType` PCM, then each buffer through
`ProcessInput` (with time and length) and `ProcessOutput`. With no clock set, `ProcessOutput` drops head frames
stamped before the latency, so latency 0 keeps them all. After each buffer the harness dumps the frame list
(obj+0x58, link +0x1818) and moves the frames to the free list (+0x60), as `GetTimedLevel` recycles them.

`sadiff gen SIGNAL OUT.pcm` writes deterministic test signals; `sadiff OUTDIR` replays `input.pcm` through the
port in the same buffers and compares every frame byte for byte (timestamp, both spectra, waveform).

**Clock mode**: `sadiff gen-events OUTDIR` first writes `OUTDIR/events.txt`, a playback script (buffers processed
ahead of a fake clock, renders at ~30 fps with jitter, pauses, stops, backward and forward seeks, latency changes
including rejected ones, stretches without a clock, both flag values, and a fetch before any audio). `run_sa.sh`
then plays it against the DLL with a fake clock object in the +0x1138 slot and records every `GetTimedLevel`
result (HRESULT, state, timestamp, levels; the output buffer is pre-filled with 0xCD so untouched fields show).
`sadiff OUTDIR` replays the script through the port and compares.

**Live mode** (`sadiff gen-live`) does the same for the app's host: the script is `LiveAnalyzer`'s own calls,
and the comparison runs the audio through `LiveAnalyzer` (not the script) and compares the levels a
visualization gets. Identical at 44.1 kHz, 48 kHz, 22.05 kHz and mono (`sa-live*`, 1200–1800 renders each, in
every play state and with both flags). Mutation testing catches a 16-bit scaling change, an ignored flag, paused
reported as playing and a clock a hop early. The survivors don't change any output: a clock shifted within a
hop still selects the newest frame, and without a clock on `ProcessOutput` the DMO stops trimming its list,
which `GetTimedLevel` then does instead.

`harness/sa_suite.sh` rebuilds a standard suite of all three modes (30 cases) and compares it in one go. Identical for 13 random scripts (44.1/48/22.05 kHz,
mono, 8-bit, mixed buffer sizes) and two hand-written ones (`sa-evA`: a rejected latency; `sa-evB`: a backward seek
between `ProcessOutput` and the next fetch). Mutation testing catches every change to the selection, the trimming,
the mono copy, the state handling, the latency check and the empty-list result.

Verified identical: 44.1/48/22.05/11.025/8/32/96 kHz, mono, 8-bit, 8-bit mono 48 kHz, buffer sizes 1000, 2048,
3996, 4410, 16000, 12346 bytes, 1 MB, two cycling patterns of mixed sizes, and the one-hop buffers the live
host uses (`sa-hop44`, `sa-hop48`, `sa-hop44m`: 5880, 6400 and 2940 bytes; one frame per hop). Mutation testing catches the in-place
window, frame-1 duplication, pending skip and its timestamp (needs mixed buffer sizes), time rebase, B's start bin,
8-bit waveform offset, the `rem` carry, the resampling overrun, and each FFT rounding point. Survivors are changes
of an ulp or so in the tables, the power sum or the accumulator, which rarely move a value across an 11-bit
mantissa step of the dB table.

## Still to decode

The double-precision path (>16-bit, 0x4b7e1321); how the clock is installed (it reports the playback position:
see "In a real WMP9").
