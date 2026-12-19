#!/usr/bin/env bash
# Import Battery's presets into Wine's registry so the harness sees them.
#   harness/import-battery-presets.sh [EXPORT.reg]
# EXPORT.reg is a regedit export of HKCU\Software\Microsoft\MediaPlayer from a real
# WMP9 install (default wmp/mediaplayer.reg; never committed). Only the Battery subtree is
# imported; Battery lists every subkey of Battery\Presets after its built-in Randomization.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
src="${1:-$root/wmp/mediaplayer.reg}"
out="$root/build/harness/battery.reg"
mkdir -p "$(dirname "$out")"
# regedit exports are UTF-16; keep the header and every [..\Battery..] section.
iconv -f UTF-16 -t UTF-8 "$src" | tr -d '\r' | awk '
    NR == 1 { print; print ""; next }
    /^\[/ { keep = index($0, "\\MediaPlayer\\Battery") > 0 }
    keep' > "$out.utf8"
iconv -f UTF-8 -t UTF-16 "$out.utf8" > "$out"
rm "$out.utf8"
wine reg delete 'HKCU\Software\Microsoft\MediaPlayer\Battery' /f >/dev/null 2>&1 || true
wine regedit /S "Z:$out"
wine reg query 'HKCU\Software\Microsoft\MediaPlayer\Battery\Presets' 2>/dev/null | grep -c Presets\\\\ || true
