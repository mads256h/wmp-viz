#!/usr/bin/env bash
# Run the reference harness under Wine against the original DLLs in wmp/.
#   harness/run.sh OUTDIR [harness options...]
# Example:
#   harness/run.sh captures/alchemy --vis alchemy --frames 300 --bmp-every 30
#
# If wmp/msvcrt.dll (XP's C runtime) exists, the visualization DLL is bound to
# it instead of Wine's builtin msvcrt. Set WMPVIZ_WINE_CRT=1 to skip that.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
[ $# -ge 1 ] || { echo "usage: $0 OUTDIR [options...]" >&2; exit 2; }
out="$1"; shift
mkdir -p "$out"
out="$(cd "$out" && pwd)"
make -s -C "$root/harness"

crt=()
if [ -f "$root/wmp/msvcrt.dll" ] && [ -z "${WMPVIZ_WINE_CRT:-}" ]; then
    # Renamed so it can't clash with Wine's builtin msvcrt, which Wine's own DLLs need.
    cp -u "$root/wmp/msvcrt.dll" "$root/build/harness/xp_msvcrt.dll"
    crt=(--crt "Z:$root/build/harness/xp_msvcrt.dll")
    # XP's msvcrt refuses to initialise unless the OS reports NT 5.1.
    if ! wine reg query 'HKCU\Software\Wine\AppDefaults\harness.exe' /v Version >/dev/null 2>&1; then
        wine reg add 'HKCU\Software\Wine\AppDefaults\harness.exe' /v Version /d winxp /f >/dev/null 2>&1
    fi
fi

# Battery draws into 8-bit palettized DirectDraw surfaces; Wine's GL renderer cannot back
# those with a texture (SetSurfaceDesc fails), its GDI renderer can. Scoped to harness.exe.
if ! wine reg query 'HKCU\Software\Wine\AppDefaults\harness.exe\Direct3D' /v renderer >/dev/null 2>&1; then
    wine reg add 'HKCU\Software\Wine\AppDefaults\harness.exe\Direct3D' /v renderer /d gdi /f >/dev/null 2>&1
fi

# The DLLs are loaded by name from the working directory.
cd "$root/wmp"
# Mesa prints EGL noise when Wine's ddraw probes for GL; it is harmless.
exec wine "$root/build/harness/harness.exe" "${crt[@]}" --out "Z:$out" "$@" \
    2> >(grep -v -E 'MESA|pci id for fd|dri2 screen' >&2)
