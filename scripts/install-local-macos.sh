#!/usr/bin/env bash
# Build, sign and install VoicePaste locally.
#
# Signing uses a stable, local self-signed identity by default.  Without one,
# macOS records Accessibility/Input Monitoring against the exact binary, so
# every rebuild leaves switches that look enabled but no longer apply.  Pass
# VOICEPASTE_SIGN_IDENTITY=- to force ad-hoc signing, or another identity name
# to use a Developer ID certificate.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TAURI="$ROOT/VoicePasteTauri/src-tauri"
BUILD_APP="$TAURI/target/release/bundle/macos/VoicePaste.app"
INSTALL_APP="/Applications/VoicePaste.app"
RUST_TARGET="$(rustc -vV | sed -n 's/^host: //p')"

IDENTITY="${VOICEPASTE_SIGN_IDENTITY:-}"
if [[ -z "$IDENTITY" ]] && security find-identity -v -p codesigning | grep -Fq '"VoicePaste Local Signing"'; then
  IDENTITY="VoicePaste Local Signing"
fi
if [[ -z "$IDENTITY" ]]; then
  echo "Creating a stable local code-signing identity…"
  "$ROOT/scripts/create-local-signing-identity.sh"
  IDENTITY="VoicePaste Local Signing"
fi
export VOICEPASTE_SIGN_IDENTITY="$IDENTITY"

echo "Building VoicePaste $(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$TAURI/Info.plist" 2>/dev/null || echo release)…"
(
  cd "$TAURI"
  swift build --product modifier_monitor -c release
  swift build --product native_stt -c release
  swift build --product NativeSTTBridge -c release
  # Ask SwiftPM for the real output directory. Older `.build/<arch>/release`
  # trees can survive a toolchain change and silently supply a stale helper.
  BIN_DIR="$(swift build -c release --show-bin-path)"
  cp "$BIN_DIR/modifier_monitor" "modifier_monitor-$RUST_TARGET"
  cp "$BIN_DIR/native_stt" "native_stt-$RUST_TARGET"
  cp "$BIN_DIR/libNativeSTTBridge.dylib" NativeSTTBridge.dylib
  rm -rf "$BUILD_APP"
  cargo tauri build --bundles app
)

test -d "$BUILD_APP"
pkill -TERM -f "$INSTALL_APP/Contents/MacOS/voicepaste" 2>/dev/null || true
pkill -TERM -f "$INSTALL_APP/Contents/MacOS/modifier_monitor" 2>/dev/null || true
sleep 1

ditto --rsrc --extattr --qtn "$BUILD_APP" "$INSTALL_APP"
"$ROOT/scripts/sign-local-macos-ad-hoc.sh" "$INSTALL_APP"

version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$INSTALL_APP/Contents/Info.plist")
BUNDLE_ID=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$INSTALL_APP/Contents/Info.plist")

# A grant recorded for an older signature never matches the new binary, but
# System Settings keeps showing its switch as enabled.  Clear every grant when
# the signing identity changes (and on every ad-hoc build, since ad-hoc hashes
# change every time) so the next request creates usable entries.
STATE_DIR="$HOME/Library/Application Support/VoicePaste"
mkdir -p "$STATE_DIR"
MARKER="$STATE_DIR/signing-identity"
PREVIOUS="$(cat "$MARKER" 2>/dev/null || true)"
if [[ "$IDENTITY" == "-" || "$PREVIOUS" != "$IDENTITY" ]]; then
  for service in Microphone SpeechRecognition Accessibility ListenEvent; do
    tccutil reset "$service" "$BUNDLE_ID" >/dev/null 2>&1 || true
  done
fi
printf '%s\n' "$IDENTITY" > "$MARKER"

echo "Installed VoicePaste $version at $INSTALL_APP"
open "$INSTALL_APP"
open 'x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone'
open 'x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility'
echo "Grant Microphone and Accessibility in System Settings, then press Refresh status in VoicePaste Settings."
