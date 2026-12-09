# VoicePaste

Voice dictation for any app: press the hotkey, speak, release — VoicePaste transcribes your words and inserts them into the active field.

![VoicePaste transcription history](../docs/images/voicepaste-history.jpg)

## Built for a quiet workflow

- local Whisper, platform speech, and OpenAI-compatible transcription endpoints;
- local transcript history without stored audio;
- Russian, English, Chinese, and automatic language selection;
- optional follow-up automations after transcription.

## Install

Download the macOS, Windows, or Linux installer from the [v2.0.1 release](https://github.com/megamen32/voicepaste-fn/releases/tag/v2.0.1). On macOS, allow Microphone, Accessibility, and Input Monitoring after first launch. If a switch is already on but VoicePaste still reports "Not granted", use **Reset access** in Settings → Permissions and enable it once more.

Local macOS builds are signed with a stable local certificate by `scripts/install-local-macos.sh`, so grants survive rebuilds; the installer clears stale grants once when the signing identity changes.

For local models, setup, and development, see the [main README](../README.md).
