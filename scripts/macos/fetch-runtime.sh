#!/usr/bin/env bash
# Downloads the pinned third-party macOS arm64 runtimes into
# apps/desktop/src-tauri/resources/bin and verifies their SHA-256 checksums:
# - k2-fsa/sherpa-onnx v2.0.3 (osx-arm64-shared-no-tts)
# - ggml-org/llama.cpp b12900 (macos-arm64, Metal + CPU)

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BIN="$ROOT/apps/desktop/src-tauri/resources/bin"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/moustache-mac-runtime.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$BIN"

verify_sha256() {
  local file="$1"
  local expected="$2"
  local actual
  if command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "$file" | awk '{print $1}')"
  else
    actual="$(sha256sum "$file" | awk '{print $1}')"
  fi
  if [[ "$actual" != "$expected" ]]; then
    echo "SHA-256 mismatch for $file: expected $expected, got $actual" >&2
    exit 1
  fi
  echo "verified $(basename "$file") $actual"
}

# sherpa-onnx v2.0.3 (osx-arm64-shared-no-tts)
SHERPA_NAME="sherpa-onnx-v2.0.3-osx-arm64-shared-no-tts"
SHERPA_SHA="611aee84500fbc8a1295c05c15afeefa74380602ddc1a212e8a703cfe76981fd"
SHERPA_ARCHIVE="$WORK/sherpa.tar.bz2"
curl -sSL -o "$SHERPA_ARCHIVE" \
  "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.3/${SHERPA_NAME}.tar.bz2"
verify_sha256 "$SHERPA_ARCHIVE" "$SHERPA_SHA"
tar -xjf "$SHERPA_ARCHIVE" -C "$WORK"
cp -a "$WORK/${SHERPA_NAME}/lib/"*.dylib "$BIN/"

# llama.cpp b12900 (macOS arm64 Metal + CPU)
LLAMA_TAG="b12900"
LLAMA_SHA="bdd085f886c173251c0b5eb7481581e1bab1a631dcd3a07584c5344cfda8cb5e"
LLAMA_ARCHIVE="$WORK/llama.tar.gz"
curl -sSL -o "$LLAMA_ARCHIVE" \
  "https://github.com/ggml-org/llama.cpp/releases/download/${LLAMA_TAG}/llama-${LLAMA_TAG}-bin-macos-arm64.tar.gz"
verify_sha256 "$LLAMA_ARCHIVE" "$LLAMA_SHA"
mkdir -p "$WORK/llama"
tar -xzf "$LLAMA_ARCHIVE" -C "$WORK/llama"
LLAMA_DIR="$(find "$WORK/llama" -maxdepth 2 -name llama-server -print -quit | xargs dirname)"
cp -a "$LLAMA_DIR/llama-server" "$BIN/"
for f in "$LLAMA_DIR/"*.dylib; do
  base="$(basename "$f")"
  if [[ "$base" == libggml-rpc* ]]; then
    continue
  fi
  cp -a "$f" "$BIN/"
done
if [[ -f "$LLAMA_DIR/LICENSE" ]]; then
  cp -f "$LLAMA_DIR/LICENSE" "$BIN/LICENSE-llama.cpp.txt"
fi
chmod +x "$BIN/llama-server"

for required in libsherpa-onnx-c-api.dylib libonnxruntime.dylib llama-server libllama.dylib libggml-metal.dylib; do
  if [[ ! -e "$BIN/$required" ]]; then
    echo "Missing $required in $BIN" >&2
    exit 1
  fi
done

ls -lh "$BIN"
