# WMP9 audio analysis: the Spectrum Analyzer DMO (wmp.dll)

Work in progress. `wmp.dll` 9.00.00.4503, image base 0x4b5b0000, no PDB, BBT-optimized: functions are split into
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
| +0x2c | byte: when set, `ProcessOutput` only copies (no analysis) |
| +0x38 | int64 latency, 100 ns units (`IWMPSpectrumAnalyzer` +0x18) |
| +0x58, +0x5c | finished-frame list head, tail (link at frame +0x1818) |
| +0x60 | free-frame list |
| +0x64 | FFT object |
| +0xa0, +0xa4 | per-channel sample window, 2048 × 4 bytes |
| +0xa8 | samples in the window |
| +0xac | per-channel waveform bytes, 2 × 0x800 |
| +0x10b8 | FFT output buffer, 2048 floats, halfcomplex: `re[k] = b[k]`, `im[k] = b[2048−k]` |
| +0x10c0 | byte: alternate analysis path (not yet decoded) |
| +0x10c8 | int64 running timestamp |
| +0x10d8.. | pending input buffer (`ProcessInput`), its flags/timestamps |
| +0x1134 | `WAVEFORMATEX *` (input type) |
| +0x1138 | clock interface (`IWMPSpectrumAnalyzer` +0x1118) |

`IMediaObject`: ProcessInput 0x4b5d0092 stores the buffer; ProcessOutput 0x4b5cfeee copies it to the output and,
for 16-bit (or wider) audio, analyses it with 0x4b722984. 8-bit audio takes 0x4b7321c1 (not decoded).

### `IWMPSpectrumAnalyzer` (methods take the +0x20 interface pointer as `this`)

| # | address | |
|---|---|---|
| 0 | 0x4b723391 | `GetTimedLevel(BOOL flag, TimedLevel *)`: the first frame whose timestamp ≥ clock time + latency. Waveforms from frame +0x800/+0xc00. Spectra from frame +0/+0x400, or from +0x1018/+0x1418 when `flag` is 0. Sets `state` 2 when playing |
| 1 | 0x4b7e1b4e | set latency, ms (0..1000) |
| 2 | 0x4b7e1b15 | get latency, ms |
| 3 | 0x4b7e1ba5 | get the byte at +0xc |
| 4 | 0x4b69e5ae | channels |
| 5 | 0x4b69e68f | sample rate |
| 6 | 0x4b69e553 | counter at +0x10; on its first call clears the byte at +0xc |

### Framing (0x4b722984)

- hop = `nSamplesPerSec / 30` samples: **30 frames per second**; window **2048** samples per channel.
- `0x4b72286b(ptr, end)` de-interleaves input into the windows (and the waveform bytes); true when full.
- Each full window: take a frame from the free list, stamp it with the running time, and for each channel
  (at most 2) call `0x4b72212c(frame, ch, window)`. Then copy the first 1024 waveform bytes to
  frame +0x800 + ch·0x400, and append the frame to the list.
- Slide both buffers left by the hop (`memmove`); the window keeps `2048 − hop` samples.

### Spectrum (0x4b72212c, per channel)

1. FFT of the window (`0x4b722791`, object +0x64) into +0x10b8.
2. Power of bins 1..1023: `(re² + im²) × 2⁻²²` (float), in place.
3. `ebx` = the first bin at or above **20 Hz**, stepping by `rate × 2⁻¹¹` (`rate/2048` Hz).
4. Spectrum B (frame +0x1018 + ch·0x400): `byte[i] = clamp(dB(bin[ebx + 1 + i]), 0, 255)` for i < 1023 − ebx; rest 0.
5. If the bin width is not 44100/2048 = 21.533203125 Hz (±0.001), branch to 0x4b721560 / 0x4b72158d (presumably
   resampling to 44.1 kHz spacing). Otherwise shift the bins down by `ebx` and convert into spectrum A
   (frame + ch·0x400), with a `> 0.0` test first.

`dB(x)` is a fast log of the float's bits: `mant[(bits >> 12) & 0x7ff] + expo[(bits >> 23) & 0xff]`, tables at
0x4b9aee18 (2048 ints, 0..10) and 0x4b9b0e18 (256 ints, step ≈ 9.63, 0 at exponent 127). Static data. 9.63 per
doubling of power means about **3.2 units per dB**.

## Harness

Proven by `build/probe/sa_probe.c`: `LoadLibrary("wmp.dll")` at its base, call the creator at 0x4b647e9b with
`IID_IMediaObject`, then QI `IWMPSpectrumAnalyzer` (obj+0x20). To do: set a PCM input type, push deterministic
PCM through ProcessInput/ProcessOutput, and dump every frame (from the list at obj+0x58, or with
`GetTimedLevel` and a fake clock) for `wmpvis-refdiff`-style comparison with the port.

## Still to decode

The FFT (`0x4b722791`: window function, scaling, algorithm), the input conversion and waveform bytes
(`0x4b72286b`), the non-44.1 kHz path, the exact spectrum A/B differences and the threshold, the 8-bit path,
the +0x10c0 alternate path, the frame recycling, and which spectrum the visualization host requests.
