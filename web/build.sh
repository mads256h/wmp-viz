#!/usr/bin/env bash
# Builds the WebAssembly module into web/pkg/. Serve the folder with any static
# server, e.g.  python3 -m http.server -d web 8000
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --profile wasm --target wasm32-unknown-unknown -p wmpvis-web
mkdir -p web/pkg
cp target/wasm32-unknown-unknown/wasm/wmpvis_web.wasm web/pkg/wmpvis.wasm
echo "web/pkg/wmpvis.wasm: $(stat -c %s web/pkg/wmpvis.wasm) bytes"
