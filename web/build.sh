#!/usr/bin/env bash
# Builds the WebAssembly modules into web/pkg/: wmpvis.wasm (one thread) and
# wmpvis-mt.wasm (threads, for cross-origin isolated pages; see web/wasm.js).
# Serve the folder with any static server, e.g.  python3 -m http.server -d web 8000
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --profile wasm --target wasm32-unknown-unknown -p wmpvis-web
cargo build --profile wasm --target wasm32-wasip1-threads -p wmpvis-web
mkdir -p web/pkg
cp target/wasm32-unknown-unknown/wasm/wmpvis_web.wasm web/pkg/wmpvis.wasm
cp target/wasm32-wasip1-threads/wasm/wmpvis_web.wasm web/pkg/wmpvis-mt.wasm
for f in web/pkg/wmpvis.wasm web/pkg/wmpvis-mt.wasm; do echo "$f: $(stat -c %s "$f") bytes"; done
