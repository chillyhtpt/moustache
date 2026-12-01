#!/usr/bin/env bash
# Builds moustache-cli (release) and places it where Tauri's externalBin
# expects it on Apple Silicon macOS (Contents/MacOS/moustache-cli).

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

cargo build --release -p moustache-cli
BIN="$ROOT/apps/desktop/src-tauri/binaries"
mkdir -p "$BIN"
cp -f "$ROOT/target/release/moustache-cli" "$BIN/moustache-cli-aarch64-apple-darwin"
chmod +x "$BIN/moustache-cli-aarch64-apple-darwin"
echo "moustache-cli ready for macOS bundling"
