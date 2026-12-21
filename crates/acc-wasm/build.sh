#!/usr/bin/env bash
# Rebuild the generic acc decoder wasm (the value layer and typed records).
# The built acc_wasm.wasm is committed so the JS loader and Node test work without a build.
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/acc_wasm.wasm ./acc_wasm.wasm
echo "built $(pwd)/acc_wasm.wasm"
