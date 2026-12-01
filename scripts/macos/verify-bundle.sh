#!/usr/bin/env bash
# Verifies Moustache.app contents (Moustache + moustache-cli + shared
# resources/bin dylibs & llama-server) and exercises the CLI + stdio MCP server.

set -euo pipefail

APP_PATH="${1:-}"
FIXTURE="${2:-}"

if [[ -z "$APP_PATH" || ! -d "$APP_PATH" ]]; then
  echo "Usage: $0 /path/to/Moustache.app /path/to/tone.wav" >&2
  exit 1
fi
if [[ -z "$FIXTURE" || ! -f "$FIXTURE" ]]; then
  echo "Missing fixture audio file: $FIXTURE" >&2
  exit 1
fi

CLI="$APP_PATH/Contents/MacOS/moustache-cli"
RES_BIN="$APP_PATH/Contents/Resources/resources/bin"

if [[ ! -x "$CLI" ]]; then
  echo "moustache-cli missing from $APP_PATH/Contents/MacOS" >&2
  exit 1
fi
for required in libsherpa-onnx-c-api.dylib libonnxruntime.dylib llama-server libggml-metal.dylib; do
  if [[ ! -e "$RES_BIN/$required" ]]; then
    echo "Missing $required in $RES_BIN" >&2
    exit 1
  fi
done

TMP_DATA="$(mktemp -d "${TMPDIR:-/tmp}/moustache-mac-cli-data.XXXXXX")"
trap 'rm -rf "$TMP_DATA"' EXIT

"$CLI" --version
INSPECT_JSON="$("$CLI" --data-dir "$TMP_DATA" inspect "$FIXTURE" --json 2>/dev/null)"
echo "$INSPECT_JSON" | grep -q '"durationSeconds"'
STATUS_JSON="$("$CLI" --data-dir "$TMP_DATA" status --json 2>/dev/null)"
echo "$STATUS_JSON" | grep -q '"aiNotes"'
MCP_OUT="$(printf '{"jsonrpc":"2.0","id":1,"method":"tools/list"}\n' | "$CLI" --data-dir "$TMP_DATA" mcp 2>/dev/null)"
echo "$MCP_OUT" | grep -q '"inspect_audio"'
echo "$MCP_OUT" | grep -q '"transcribe_file"'
echo "Verified Moustache.app + moustache-cli + shared macOS resources/bin."
