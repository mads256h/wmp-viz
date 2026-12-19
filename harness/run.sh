#!/usr/bin/env bash
# Run the reference harness under Wine against the original DLLs in wmp/.
#   harness/run.sh OUTDIR [harness options...]
# Example:
#   harness/run.sh captures/alchemy --vis alchemy --frames 300 --bmp-every 30
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
[ $# -ge 1 ] || { echo "usage: $0 OUTDIR [options...]" >&2; exit 2; }
out="$1"; shift
mkdir -p "$out"
out="$(cd "$out" && pwd)"
make -s -C "$root/harness"
# The DLLs are loaded by name from the working directory.
cd "$root/wmp"
# Mesa prints EGL noise when Wine's ddraw probes for GL; it is harmless.
exec wine "$root/build/harness/harness.exe" --out "Z:$out" "$@" 2> >(grep -v -E 'MESA|pci id for fd|dri2 screen' >&2)
