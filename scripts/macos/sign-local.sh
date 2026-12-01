#!/usr/bin/env bash
# Creates (if needed) and signs local Moustache macOS bundles with a persistent
# self-signed Keychain certificate so macOS preserves TCC grants (Microphone,
# Accessibility, Input Monitoring, System Audio Capture) across dev rebuilds
# without requiring a paid Apple Developer ID.

set -euo pipefail

CERT_NAME="${MOUSTACHE_DEV_CERT:-Moustache Local Dev}"
APP_PATH="${1:-}"

if [[ -z "$APP_PATH" || ! -d "$APP_PATH" ]]; then
  echo "Usage: $0 /path/to/Moustache.app"
  exit 1
fi

if ! security find-identity -v -p codesigning | grep -Fq "$CERT_NAME"; then
  echo "No '$CERT_NAME' code-signing certificate found in login keychain."
  echo "Create a self-signed Code Signing certificate in Keychain Access -> Certificate Assistant -> Create a Certificate named '$CERT_NAME', then re-run this script."
  exit 2
fi

codesign --force --deep --sign "$CERT_NAME" --options runtime --timestamp=none "$APP_PATH"
codesign --verify --verbose=2 "$APP_PATH"
echo "Signed $APP_PATH with $CERT_NAME (TCC grants preserved)."
