#!/usr/bin/env bash
# Run wmp.dll's Spectrum Analyzer DMO over a PCM file under Wine.
#   harness/run_sa.sh OUTDIR PCMFILE [--rate 44100] [--channels 2] [--bits 16] [--chunk BYTES]
# Writes OUTDIR/meta.txt and OUTDIR/sa.raw, and copies the input to OUTDIR/input.pcm
# so the capture is self-contained for `sadiff OUTDIR`.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
[ $# -ge 2 ] || { echo "usage: $0 OUTDIR PCMFILE [options...]" >&2; exit 2; }
out="$1"; pcm="$2"; shift 2
mkdir -p "$out"
out="$(cd "$out" && pwd)"
cp "$pcm" "$out/input.pcm"
make -s -C "$root/harness" ../build/harness/sa_harness.exe
# Pass wmp.dll by full path: by name, Wine would load its own builtin wmp.dll.
WINEDEBUG="${WINEDEBUG:--all}" exec wine "$root/build/harness/sa_harness.exe" \
    --dll "Z:$root/wmp/wmp.dll" --in "Z:$out/input.pcm" --out "Z:$out" "$@"
