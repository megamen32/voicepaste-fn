#!/usr/bin/env bash
# Create a minimal macOS drag-and-drop installer image:
# VoicePaste.app → Applications.
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "Usage: $0 /path/to/VoicePaste.app /path/to/VoicePaste.dmg" >&2
  exit 64
fi

APP="$1"
OUTPUT="$2"
[[ -d "$APP" ]] || { echo "App bundle not found: $APP" >&2; exit 66; }

STAGE="$(mktemp -d "${TMPDIR:-/tmp}/voicepaste-dmg.XXXXXX")"
cleanup() { rm -rf "$STAGE"; }
trap cleanup EXIT

ditto "$APP" "$STAGE/VoicePaste.app"
ln -s /Applications "$STAGE/Applications"
mkdir -p "$(dirname "$OUTPUT")"
hdiutil create -quiet -volname "VoicePaste" -srcfolder "$STAGE" -ov -format UDZO "$OUTPUT"
echo "Created $OUTPUT"
