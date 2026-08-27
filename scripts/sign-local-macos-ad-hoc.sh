#!/usr/bin/env bash
# Sign every executable in a local VoicePaste build ad-hoc.  This intentionally
# needs no Apple Developer certificate; each local build can be authorised via
# macOS System Settings by the app's own permission flow.
set -euo pipefail

APP_PATH="${1:-/Applications/VoicePaste.app}"
CONTENTS="$APP_PATH/Contents"

if [[ ! -d "$CONTENTS" ]]; then
  echo "VoicePaste app was not found: $APP_PATH" >&2
  exit 64
fi

sign_if_present() {
  local identifier="$1"
  local path="$2"
  [[ -e "$path" ]] || return 0
  codesign --force --sign - --identifier "$identifier" "$path"
}

# Sign nested code first; the outer bundle signature then records it.  Do not
# use --deep: the permission-sensitive code runs in the main app process.
sign_if_present com.bezrabotnyi.voicepaste.modifier-monitor "$CONTENTS/MacOS/modifier_monitor"
sign_if_present com.bezrabotnyi.voicepaste.native-stt "$CONTENTS/MacOS/native_stt"
sign_if_present com.bezrabotnyi.voicepaste.paste-probe "$CONTENTS/MacOS/paste_probe"
sign_if_present com.bezrabotnyi.voicepaste.model-probe "$CONTENTS/MacOS/voicepaste-model-probe"
sign_if_present com.bezrabotnyi.voicepaste.native-stt-bridge "$CONTENTS/Resources/NativeSTTBridge.dylib"
sign_if_present com.bezrabotnyi.voicepaste "$CONTENTS/MacOS/voicepaste"
codesign --force --sign - --identifier com.bezrabotnyi.voicepaste "$APP_PATH"
codesign --verify --deep --strict "$APP_PATH"

echo "Ad-hoc signed local build: $APP_PATH"
