#!/usr/bin/env bash
# Reset stale TCC entries after replacing an ad-hoc/local VoicePaste build.
# macOS deliberately does not allow scripts to grant privacy permissions.
set -euo pipefail

if [[ ${EUID:-$(id -u)} -eq 0 ]]; then
  echo "Do not use sudo: TCC permissions belong to the logged-in user."
  echo "Run: bash /Applications/VoicePaste.app/Contents/Resources/scripts/repair-macos-permissions.sh"
  exit 64
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CONTENTS_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
APP_PATH="$(cd "$CONTENTS_DIR/.." && pwd)"
PLIST="$CONTENTS_DIR/Info.plist"
BUNDLE_ID="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$PLIST")"

echo "Resetting stale VoicePaste permissions for $BUNDLE_ID"
pkill -TERM -f "$APP_PATH/Contents/MacOS/voicepaste" 2>/dev/null || true
pkill -TERM -f "$APP_PATH/Contents/MacOS/modifier_monitor" 2>/dev/null || true

# Reset failures are non-fatal: macOS versions expose different service names.
for service in Microphone SpeechRecognition Accessibility ListenEvent; do
  tccutil reset "$service" "$BUNDLE_ID" 2>/dev/null || true
done

open "$APP_PATH"
open 'x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone'
open 'x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent'
open 'x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility'

cat <<'EOF'

VoicePaste was restarted and the three System Settings pages were opened.
Allow VoicePaste when macOS asks for Microphone, then enable its switches in
Input Monitoring and Accessibility. Restart VoicePaste once after toggling.
EOF
