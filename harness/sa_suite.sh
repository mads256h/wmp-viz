#!/usr/bin/env bash
# Verify the audio analysis port (wmpvis_core::sa and wmpvis_core::live) against wmp.dll's
# Spectrum Analyzer DMO, in one go.
#
#   harness/sa_suite.sh [OUTDIR]     build the standard suite in OUTDIR (default captures/sa-suite)
#                                    under Wine, then compare every case
#   harness/sa_suite.sh --existing   only compare: every captures/sa-*/ capture already made
#
# Needs target/release/sadiff (cargo build --release -p wmpvis-refdiff) and, to build the suite,
# Wine and wmp/wmp.dll (see harness/README.md). Exits non-zero if any case differs.
#
# Three kinds of case (docs/re/wmp-spectrum.md):
#   frames  PCM through ProcessInput/ProcessOutput; every frame compared (framing, FFT, spectra)
#   events  a playback script against a fake clock; every GetTimedLevel result compared
#   live    the script of the app's live host; LiveAnalyzer's levels compared with what WMP's
#           host would pass to the visualization
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
sadiff="$root/target/release/sadiff"
[ -x "$sadiff" ] || { echo "build sadiff first: cargo build --release -p wmpvis-refdiff" >&2; exit 2; }

compare() { # DIR
    local out
    if out="$("$sadiff" "$1" --quiet 2>&1)"; then
        pass=$((pass + 1))
        printf '  ok    %s\n' "$(basename "$1")"
    else
        fail=$((fail + 1))
        printf '  FAIL  %s\n%s\n' "$(basename "$1")" "$(sed 's/^/        /' <<<"$out")"
    fi
}
pass=0 fail=0

if [ "${1:-}" = "--existing" ]; then
    shopt -s nullglob
    dirs=("$root"/captures/sa-*/)
    [ ${#dirs[@]} -gt 0 ] || { echo "no captures/sa-*/ to compare" >&2; exit 2; }
    skipped=0
    for d in "${dirs[@]}"; do
        [ -f "$d/meta.txt" ] || continue
        # Early probes predate run_sa.sh copying the input into the capture.
        if [ ! -f "$d/input.pcm" ]; then
            skipped=$((skipped + 1))
            printf '  skip  %s (no input.pcm)\n' "$(basename "$d")"
            continue
        fi
        compare "${d%/}"
    done
    echo "$pass identical, $fail differ, $skipped skipped"
    [ $fail -eq 0 ]
    exit
fi

out="${1:-$root/captures/sa-suite}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
pcm="$out/pcm"
mkdir -p "$pcm"

# name kind rate channels bits chunk(s) [seed]
cases=(
    # Sample rates (the hop is rate/30; non-44.1 kHz spectra are resampled for spectrum A).
    "r44     frames 44100 2 16 17640"
    "r48     frames 48000 2 16 19200"
    "r32     frames 32000 2 16 12800"
    "r22     frames 22050 2 16 8820"
    "r11     frames 11025 2 16 4408"
    "r8      frames 8000  2 16 3200"
    "r96     frames 96000 2 16 38400"
    # Formats.
    "mono    frames 44100 1 16 8820"
    "b8      frames 44100 2 8  8820"
    "b8m48   frames 48000 1 8  4800"
    # Buffer sizes: framing restarts and the pending skip depend on them.
    "c1000   frames 44100 2 16 1000"
    "c3996   frames 44100 2 16 3996"
    "c12346  frames 48000 1 16 12346"
    "cbig    frames 44100 2 16 1000000"
    "var1    frames 44100 2 16 2000,16000,800,9000,4000,23000"
    "var2    frames 48000 2 16 1200,30000,5000,640"
    # One hop per buffer, as the live host feeds it.
    "hop44   frames 44100 2 16 5880"
    "hop48   frames 48000 2 16 6400"
    "hop44m  frames 44100 1 16 2940"
    # Clock scripts: pauses, stops, seeks, latency changes, no clock, both flags.
    "ev44    events 44100 2 16 17640 1"
    "ev44b   events 44100 2 16 17640 8"
    "ev48    events 48000 2 16 19200 3"
    "evmono  events 44100 1 16 8820 4"
    "ev8bit  events 22050 2 8  4410 5"
    "evvar   events 44100 2 16 2000,16000,800,9000 6"
    "evvar48 events 48000 1 16 1920,48000 7"
    # The app's live host (wmpvis_core::live).
    "live44  live   44100 2 16 - 1"
    "live48  live   48000 2 16 - 2"
    "live44m live   44100 1 16 - 3"
    "live22  live   22050 2 16 - 4"
)

for c in "${cases[@]}"; do
    read -r name kind rate ch bits chunk seed <<<"$c"
    seed="${seed:-1}"
    dir="$out/$name"
    rm -rf "$dir"
    seconds=12
    [ "$kind" = frames ] || seconds=20
    input="$pcm/$rate-$ch-$bits-$seed.pcm"
    [ -f "$input" ] || "$sadiff" gen mix "$input" --rate "$rate" --channels "$ch" --bits "$bits" \
        --seconds "$seconds" --seed "$seed" >/dev/null
    case "$kind" in
        events) "$sadiff" gen-events "$dir" --rate "$rate" --channels "$ch" --bits "$bits" --chunk "$chunk" \
                    --seconds "$seconds" --seed "$seed" >/dev/null ;;
        live)   chunk=$((rate / 30 * ch * 2))
                "$sadiff" gen-live "$dir" --rate "$rate" --channels "$ch" --seconds "$seconds" --seed "$seed" >/dev/null ;;
    esac
    if ! "$root/harness/run_sa.sh" "$dir" "$input" --rate "$rate" --channels "$ch" --bits "$bits" \
        --chunk "$chunk" >"$dir.log" 2>&1; then
        fail=$((fail + 1))
        printf '  FAIL  %s: the DLL run failed (%s)\n' "$name" "$dir.log"
        continue
    fi
    rm -f "$dir.log"
    compare "$dir"
done
echo "$pass identical, $fail differ"
[ $fail -eq 0 ]
