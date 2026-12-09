#!/usr/bin/env bash
# Sign a local VoicePaste build with the stable local identity when one is
# available, otherwise ad-hoc.  The stable identity matters: macOS records
# Accessibility and Input Monitoring against the signature, so an ad-hoc
# rebuild leaves a System Settings switch that looks enabled but no longer
# authorises the new binary.  This intentionally needs no Apple Developer
# account; scripts/create-local-signing-identity.sh creates the local key.
set -euo pipefail

APP_PATH="${1:-/Applications/VoicePaste.app}"
CONTENTS="$APP_PATH/Contents"

if [[ ! -d "$CONTENTS" ]]; then
  echo "VoicePaste app was not found: $APP_PATH" >&2
  exit 64
fi

IDENTITY="${VOICEPASTE_SIGN_IDENTITY:-}"
if [[ -z "$IDENTITY" ]]; then
  if security find-identity -v -p codesigning | grep -Fq '"VoicePaste Local Signing"'; then
    IDENTITY="VoicePaste Local Signing"
  else
    IDENTITY="-"
  fi
fi

sign_if_present() {
  local identifier="$1"
  local path="$2"
  [[ -e "$path" ]] || return 0
  codesign --force --sign "$IDENTITY" --identifier "$identifier" "$path"
}

# Sign nested code first; the outer bundle signature then records it.  Do not
# use --deep: the permission-sensitive code runs in the main app process.
for nested_app in "$CONTENTS"/Resources/*.app; do
  [[ -d "$nested_app" ]] || continue
  codesign --force --sign "$IDENTITY" "$nested_app"
done
sign_if_present com.bezrabotnyi.voicepaste.modifier-monitor "$CONTENTS/MacOS/modifier_monitor"
sign_if_present com.bezrabotnyi.voicepaste.native-stt "$CONTENTS/MacOS/native_stt"
sign_if_present com.bezrabotnyi.voicepaste.paste-probe "$CONTENTS/MacOS/paste_probe"
sign_if_present com.bezrabotnyi.voicepaste.model-probe "$CONTENTS/MacOS/voicepaste-model-probe"
sign_if_present com.bezrabotnyi.voicepaste.native-stt-bridge "$CONTENTS/Resources/NativeSTTBridge.dylib"
sign_if_present com.bezrabotnyi.voicepaste "$CONTENTS/MacOS/voicepaste"
codesign --force --sign "$IDENTITY" --identifier com.bezrabotnyi.voicepaste "$APP_PATH"
codesign --verify --deep --strict "$APP_PATH"

if [[ "$IDENTITY" == "-" ]]; then
  echo "Ad-hoc signed local build: $APP_PATH"
  echo "Accessibility/Input Monitoring grants will not survive the next rebuild."
else
  echo "Signed with '$IDENTITY': $APP_PATH"
fi
