#!/usr/bin/env bash
# Renders the README's screenshots with the port itself (no window, no audio):
# every visualization fed the deterministic test signal (wmpvis_core::synth), seed 7.
#   original/ID.png    the original's picture at its own size, enlarged by whole pixels
#   enhanced/ID.webp   enhanced mode in a 1280x720 window
#   compare.webp       Battery, one frame: original stretched to the window | enhanced
#   battery.webp       a few seconds of enhanced Battery, animated
# Run inside `nix develop` from the repository root; needs ImageMagick (`nix shell
# nixpkgs#imagemagick` is enough).
set -euo pipefail
cd "$(dirname "$0")"
out=$PWD
cargo build --release -q -p wmpvis-refdiff --bin snaps
snaps=$(cd ../.. && pwd)/target/release/snaps
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
F=400
# id:preset (the snaps index; Battery's 0 is Randomization, then the stock presets)
shots="alchemy:0 ambience:4 bars:2 battery:4 particle:0 plenoptic:4 spikes:0"
mkdir -p original enhanced
for s in $shots; do
  id=${s%:*} p=${s#*:}
  "$snaps" "$tmp/o" 384x288 --original --vis "$id" --preset "$p" --frames $F
  "$snaps" "$tmp/e" 1280x720 --vis "$id" --preset "$p" --frames $F
  o=$tmp/o/$id-p$p-f$F.ppm
  # Whole-pixel enlargement to 768 wide (x2, or x3 for the 256x192 pictures).
  w=$(magick identify -format %w "$o")
  magick "$o" -filter point -resize $((768 / w * 100))% "original/$id.png"
  magick "$tmp/e/$id-p$p-f$F.ppm" -quality 90 "enhanced/$id.webp"
done
# The same Battery frame both ways in a 1280x720 window: the original's 384x288
# stretched to fill it (pixel doubling, as WMP's StretchBlt), then enhanced mode.
magick "$tmp/o/battery-p4-f$F.ppm" -filter point -resize 1280x720! "$tmp/stretched.png"
magick "$tmp/stretched.png" -crop 640x720+320+0 +repage "$tmp/l.png"
magick "$tmp/e/battery-p4-f$F.ppm" -crop 640x720+320+0 +repage "$tmp/r.png"
magick "$tmp/l.png" "$tmp/r.png" +append -fill white -draw "rectangle 638,0 641,720" -quality 90 compare.webp
# Animation: 4 seconds of enhanced Battery at 30 fps, 640x360.
"$snaps" "$tmp/a" 640x360 --vis battery --preset 4 --frames "$(seq -s, 300 419)"
magick -delay 100x3000 "$tmp"/a/battery-p4-f{300..419}.ppm -loop 0 -quality 60 battery.webp
ls -l "$out" "$out/original" "$out/enhanced"
