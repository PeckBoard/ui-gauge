#!/usr/bin/env bash
# Build the Peckboard ui-gauge plugin as a WebAssembly component and pack it
# with manifest.json.
#
# Output: dist/ui-gauge.wasm (install it from the Plugins screen or the
# plugin registry, id `ui-gauge`).
# Needs the wasm32-wasip2 target and `peck-plugin` (cargo install --git
# https://github.com/PeckBoard/peckboard --tag <SDK tag> peckboard-plugin-tool),
# or PECK_PLUGIN pointing at it.
set -euo pipefail

cd "$(dirname "$0")"

rustup target add wasm32-wasip2 >/dev/null 2>&1 || true

cargo build --target wasm32-wasip2 --release

TARGET_DIR="${CARGO_TARGET_DIR:-target}"
WASM="$TARGET_DIR/wasm32-wasip2/release/peckboard_ui_gauge_plugin.wasm"
PECK_PLUGIN="${PECK_PLUGIN:-peck-plugin}"
mkdir -p dist
"$PECK_PLUGIN" pack "$WASM" manifest.json -o dist/ui-gauge.wasm
"$PECK_PLUGIN" check --repo . dist/ui-gauge.wasm
ls -lh dist/ui-gauge.wasm
