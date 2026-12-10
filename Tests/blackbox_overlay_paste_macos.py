#!/usr/bin/env python3
"""Focused macOS canary for clipboard isolation, fullscreen overlay and paste timing.

Three shipping defects share one end-to-end path, so a single run guards all
three:

1. Live preview must never write the system clipboard. Before the fix every
   preview chunk replaced the clipboard mid-recording.
2. The overlay must be visible while another app owns a fullscreen Space. A
   floating-level window stays on the desktop Space, so the indicator was
   invisible exactly when it was needed.
3. The transcript must be pasted before the overlay hides. Reactivating the
   captured target after the hide animation made the user wait, and keystrokes
   typed in between landed in the wrong app.

Category: slow focused integration canary. Two scenarios record ~4.5 s each
plus app launches. Expected PASS within 60 s; treat anything over 90 s as a
defect. This is not part of the ordinary release run.

Requirements: macOS, the built bundle, Xcode command line tools (swiftc) for
the key injector and window probe, an installed TextEdit, and Accessibility
plus Automation grants for the invoking terminal. Missing tools or a missing
bundle skip cleanly.

The test terminates a running VoicePaste instance so exactly one modifier
monitor observes the injected Fn events, then relaunches the app afterwards
unless --no-restore is given. It never changes TCC or persistent settings.
"""

from __future__ import annotations

import argparse
import array
import json
import math
import os
import platform
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_APP = Path("/Applications/VoicePaste.app")
KEY_INJECTOR = ROOT / "VoicePasteTauri" / "src-tauri" / "scripts" / "key_injector.swift"
WINDOW_PROBE = ROOT / "Tests" / "window_probe.swift"

FN_KEYCODE = 63
RECORD_HOLD_S = 4.5
SAMPLE_INTERVAL_S = 0.35
COMPLETION_TIMEOUT_S = 25.0
SENTINEL = "KAIMU-SENTINEL"
EXPECTED_TEXT = "Тестовая фраза для канарейки буфера и оверлея."
PREVIEW_TEXT = "Промежуточный фрагмент"
MIN_OVERLAY_VISIBLE_RATIO = 0.7


class Skip(Exception):
    """Environment cannot host the canary; report it and exit successfully."""


def run(args, *, input_text=None, timeout=30, env=None, cwd=None):
    return subprocess.run(
        args,
        input=input_text,
        capture_output=True,
        text=True,
        timeout=timeout,
        env=env,
        cwd=cwd,
        check=False,
    )


def osascript(script, timeout=30):
    result = run(["osascript", "-e", script], timeout=timeout)
    if result.returncode != 0:
        raise Skip(f"osascript failed: {result.stderr.strip()[:300]}")
    return result.stdout.strip()


def compile_swift(source: Path, target: Path) -> Path:
    result = run(["swiftc", "-O", str(source), "-o", str(target)], timeout=180)
    if result.returncode != 0:
        raise Skip(f"swiftc could not build {source.name}: {result.stderr.strip()[:300]}")
    return target


def write_fixture_wav(path: Path, sample_rate: int = 16_000) -> Path:
    """Two distinguishable loudness levels so a partial chunk is recognizable.

    The final upload carries the whole recording (both levels, 3000 and 6000),
    while a live-preview chunk usually carries only one. That lets the fixture
    server return preview text for chunks and the final text for the complete
    recording without guessing from request order.
    """
    segments = [
        (0, 200),
        (3000, 600),
        (0, 500),
        (6000, 600),
        (0, 500),
        (3000, 600),
        (0, 500),
        (6000, 1200),
    ]
    samples = array.array("h")
    for amplitude, milliseconds in segments:
        count = int(sample_rate * milliseconds / 1000)
        for index in range(count):
            wave = int(math.sin(2 * math.pi * 440 * index / sample_rate) * amplitude)
            samples.append(max(-32768, min(32767, wave)))
    payload = samples.tobytes()
    header = struct.pack(
        "<4sI4s4sIHHIIHH4sI",
        b"RIFF",
        36 + len(payload),
        b"WAVE",
        b"fmt ",
        16,
        1,
        1,
        sample_rate,
        sample_rate * 2,
        2,
        16,
        b"data",
        len(payload),
    )
    path.write_bytes(header + payload)
    return path


def wav_levels(payload: bytes) -> tuple[bool, bool]:
    """Report whether the uploaded WAV contains the 3000 and 6000 levels."""
    start = payload.find(b"RIFF")
    if start < 0:
        return (False, False)
    data = payload.find(b"data", start + 12)
    if data < 0 or data + 8 > len(payload):
        return (False, False)
    size = min(struct.unpack_from("<I", payload, data + 4)[0], len(payload) - data - 8)
    samples = payload[data + 8:data + 8 + size]
    quiet = loud = False
    usable = len(samples) - (len(samples) % 2)
    for offset in range(0, usable, 2):
        amplitude = abs(struct.unpack_from("<h", samples, offset)[0])
        if 2700 <= amplitude <= 3300:
            quiet = True
        elif 5700 <= amplitude <= 6300:
            loud = True
        if quiet and loud:
            break
    return (quiet, loud)


class FixtureServer:
    """Loopback OpenAI-compatible endpoint that distinguishes chunks from the
    complete recording.

    Preview chunks get PREVIEW_TEXT, so a regression that copies preview text
    to the clipboard is visible in the sampled clipboard. The complete
    recording gets EXPECTED_TEXT.
    """

    def __init__(self, text: str, preview_text: str = PREVIEW_TEXT):
        self.text = text
        self.preview_text = preview_text
        self.requests = 0
        self.preview_requests = 0
        handler = self._handler()
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.port = self.httpd.server_address[1]
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)

    def _handler(server_self):
        class Handler(BaseHTTPRequestHandler):
            def do_POST(self):  # noqa: N802 - http.server API
                length = int(self.headers.get("content-length") or 0)
                body = self.rfile.read(length)
                server_self.requests += 1
                quiet, loud = wav_levels(body)
                if quiet and loud:
                    text = server_self.text
                elif quiet or loud:
                    server_self.preview_requests += 1
                    text = server_self.preview_text
                else:
                    text = ""
                payload = json.dumps({"text": text}).encode("utf-8")
                self.send_response(200)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

            def log_message(self, *_args):
                pass

        return Handler

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_exc):
        self.httpd.shutdown()
        self.httpd.server_close()


def write_config(path: Path, port: int, realtime_preview: bool) -> Path:
    config = {
        "base_url": f"http://127.0.0.1:{port}/v1",
        "api_key": "overlay-paste-canary",
        "model": "whisper-1",
        "remote_models": [],
        "local_model": "whisper-base",
        "local_command": None,
        "remote_provider": "openai",
        "language": "auto",
        "realtime_preview": realtime_preview,
        "vad_sensitivity": 0.65,
        "vad_silence_ms": 500,
        "recording_delay": 0.2,
        "hide_delay": 0.8,
        "hotkey": "fn",
        "activation_mode": "hold",
        "overlay_centered": False,
        "wake_server_on_start": False,
        "realtime_chunk_interval": 1.0 if realtime_preview else 5.0,
        "local_fallback": False,
        "autostart": False,
        "history_retention_days": 1,
        "engine_order": ["remote"],
        "ui_language": "en",
    }
    path.write_text(json.dumps(config, indent=2), encoding="utf-8")
    return path


def textedit_document() -> str:
    return osascript(
        'tell application "TextEdit"\n'
        "  if (count of documents) = 0 then make new document\n"
        "  get text of document 1\n"
        "end tell"
    )


def textedit_clear() -> None:
    osascript(
        'tell application "TextEdit"\n'
        "  if (count of documents) = 0 then make new document\n"
        '  set text of document 1 to ""\n'
        "end tell"
    )


def textedit_fullscreen_state() -> str:
    """Return "true"/"false"/"none".

    AX only reports a window once TextEdit is frontmost and its Space
    animation has settled, so "none" means "ask again later", never "not
    fullscreen". A zoomed window reports "false", which keeps this check
    honest about testing a real fullscreen Space.
    """
    script = (
        'tell application "System Events"\n'
        '  tell process "TextEdit"\n'
        "    repeat with w in windows\n"
        "      try\n"
        '        if (subrole of w) as string is "AXStandardWindow" then\n'
        '          return (value of attribute "AXFullScreen" of w) as string\n'
        "        end if\n"
        "      end try\n"
        "    end repeat\n"
        '    return "none"\n'
        "  end tell\n"
        "end tell"
    )
    try:
        return osascript(script)
    except Skip:
        return "none"


def press_fullscreen_toggle() -> None:
    """Press the locale-independent fullscreen menu item.

    System Events `keystroke ... using {command down, control down}` is
    silently dropped in a fullscreen Space, so the menu item is identified by
    its shortcut metadata instead of its localized title.
    """
    osascript('tell application "TextEdit" to activate')
    time.sleep(0.8)
    clicked = osascript(
        'tell application "System Events"\n'
        '  tell process "TextEdit"\n'
        "    repeat with mb in menu bar items of menu bar 1\n"
        "      try\n"
        "        repeat with mi in menu items of menu 1 of mb\n"
        "          try\n"
        '            if (value of attribute "AXMenuItemCmdChar" of mi) as string is "F" then\n'
        '              if ((value of attribute "AXMenuItemCmdModifiers" of mi) as integer) is 24 then\n'
        "                click mi\n"
        '                return "clicked"\n'
        "              end if\n"
        "            end if\n"
        "          end try\n"
        "        end repeat\n"
        "      end try\n"
        "    end repeat\n"
        '    return "not-found"\n'
        "  end tell\n"
        "end tell"
    )
    if clicked != "clicked":
        raise AssertionError("fullscreen menu item was not found in TextEdit")


def ensure_textedit_fullscreen(want: bool) -> None:
    """Toggle at most a few times and never while AX still reports "none".

    Blindly re-pressing during the Space animation alternates between the two
    states and leaves the target wherever the last keystroke landed.
    """
    deadline = time.monotonic() + 30
    presses = 0
    unknown_checks = 0
    state = "none"
    while time.monotonic() < deadline:
        osascript('tell application "TextEdit" to activate')
        time.sleep(0.9)
        state = textedit_fullscreen_state()
        if state == ("true" if want else "false"):
            # Let the Space switch finish before the target is used.
            time.sleep(1.4 if want else 0.6)
            return
        if state == "none" and unknown_checks < 3:
            unknown_checks += 1
            time.sleep(0.7)
            continue
        unknown_checks = 0
        if presses >= 3:
            time.sleep(0.7)
            continue
        press_fullscreen_toggle()
        presses += 1
        time.sleep(2.0)
    raise AssertionError(
        f"TextEdit refused to switch fullscreen={want} (last AX state={state!r})"
    )


def focus_textedit() -> None:
    osascript(
        'tell application "System Events" to tell process "TextEdit" to set frontmost to true'
    )
    time.sleep(0.7)


def read_clipboard() -> str:
    return run(["pbpaste"]).stdout


def write_clipboard(text: str) -> None:
    run(["pbcopy"], input_text=text)


def terminate_app() -> None:
    run(["pkill", "-x", "voicepaste"])
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        if run(["pgrep", "-x", "voicepaste"]).stdout.strip() == "":
            return
        time.sleep(0.2)
    run(["pkill", "-9", "-x", "voicepaste"])
    time.sleep(0.5)


def launch_app(app: Path, config: Path, fixture: Path, overlay_log: Path,
               realtime_preview: bool):
    executable = app / "Contents" / "MacOS" / "voicepaste"
    environment = {key: value for key, value in os.environ.items() if not key.startswith("VOICEPASTE_")}
    environment.update(
        {
            "VOICEPASTE_CONFIG": str(config),
            "VOICEPASTE_TEST_AUDIO": str(fixture),
            "VOICEPASTE_TEST_OVERLAY_LOG": str(overlay_log),
        }
    )
    if realtime_preview:
        # The live-preview worker reads this fixture at real-time pace, which
        # makes chunk timing deterministic without a microphone.
        environment["VOICEPASTE_TEST_LIVE_AUDIO"] = str(fixture)
    process = subprocess.Popen(
        [str(executable)],
        cwd=str(executable.parent),
        env=environment,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
    )
    time.sleep(2.2)
    if process.poll() is not None:
        stderr = process.stderr.read() if process.stderr else ""
        raise AssertionError(f"VoicePaste exited during startup: {stderr[-800:]}")
    return process


def stop_app(process) -> None:
    if process.poll() is not None:
        return
    process.send_signal(signal.SIGTERM)
    try:
        process.wait(timeout=6)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait(timeout=5)


def overlay_windows(probe: Path) -> list[dict]:
    result = run([str(probe), "voicepaste"], timeout=15)
    if result.returncode != 0 or not result.stdout.strip():
        return []
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError:
        return []


def overlay_is_visible(probe: Path) -> bool:
    for window in overlay_windows(probe):
        if window.get("onscreen") and (window.get("bounds") or {}).get("width", 0) > 0:
            return True
    return False


def overlay_hidden_at(overlay_log: Path, since: float) -> float | None:
    try:
        lines = overlay_log.read_text(encoding="utf-8").splitlines()
    except FileNotFoundError:
        return None
    for line in lines:
        if line.startswith("hidden"):
            return round(time.monotonic() - since, 2)
    return None


def inject(injector: Path, action: str) -> None:
    result = run([str(injector), str(FN_KEYCODE), action], timeout=20)
    if result.returncode != 0:
        raise AssertionError(f"key injector {action} failed: {result.stderr.strip()[:300]}")


def record_once(label: str, fullscreen: bool, app: Path, config: Path, fixture: Path,
                injector: Path, probe: Path, workdir: Path,
                realtime_preview: bool) -> dict:
    overlay_log = workdir / f"overlay-{label}.log"
    overlay_log.unlink(missing_ok=True)

    process = launch_app(app, config, fixture, overlay_log, realtime_preview)
    try:
        ensure_textedit_fullscreen(False)
        textedit_clear()
        write_clipboard(SENTINEL)
        focus_textedit()
        if fullscreen:
            ensure_textedit_fullscreen(True)
            focus_textedit()

        state = textedit_fullscreen_state()
        if fullscreen and state != "true":
            raise AssertionError(f"target never entered fullscreen (state={state})")

        inject(injector, "down")
        clipboard_sequence: list[str] = []
        overlay_samples: list[bool] = []
        started = time.monotonic()
        while time.monotonic() - started < RECORD_HOLD_S:
            current = read_clipboard()
            if not clipboard_sequence or clipboard_sequence[-1] != current:
                clipboard_sequence.append(current)
            overlay_samples.append(overlay_is_visible(probe))
            time.sleep(SAMPLE_INTERVAL_S)
        inject(injector, "up")
        released = time.monotonic()

        text_at = None
        overlay_gone = None
        deadline = released + COMPLETION_TIMEOUT_S
        while time.monotonic() < deadline:
            if text_at is None and textedit_document().strip():
                text_at = round(time.monotonic() - released, 2)
            if overlay_gone is None:
                overlay_gone = overlay_hidden_at(overlay_log, released)
            if text_at is not None and overlay_gone is not None:
                break
            time.sleep(0.1)

        time.sleep(0.4)
        text = textedit_document().strip()
        return {
            "label": label,
            "fullscreen": state == "true",
            "clipboard_during_recording": clipboard_sequence,
            "preview_text_leaked": any(PREVIEW_TEXT in value for value in clipboard_sequence),
            "overlay_samples": f"{sum(overlay_samples)}/{len(overlay_samples)}",
            "overlay_visible_ratio": round(
                sum(overlay_samples) / len(overlay_samples), 2
            ) if overlay_samples else 0.0,
            "text": text[:120],
            "text_at_s": text_at,
            "overlay_gone_s": overlay_gone,
            "paste_before_overlay_left": (
                text_at is not None and overlay_gone is not None and text_at < overlay_gone
            ),
            "clipboard_after": read_clipboard(),
            "overlay_log": overlay_log.read_text(encoding="utf-8").splitlines()
            if overlay_log.exists() else [],
        }
    finally:
        stop_app(process)


def assert_scenario(row: dict) -> None:
    label = row["label"]
    problems = []
    if row["clipboard_during_recording"] != [SENTINEL]:
        detail = "preview text leaked" if row["preview_text_leaked"] else "unexpected value"
        problems.append(
            f"clipboard changed while recording ({detail}): "
            f"{row['clipboard_during_recording']!r}"
        )
    if row["overlay_visible_ratio"] < MIN_OVERLAY_VISIBLE_RATIO:
        problems.append(
            f"overlay visible in only {row['overlay_samples']} samples"
        )
    if EXPECTED_TEXT not in row["text"]:
        problems.append(f"transcript never landed in the target: {row['text']!r}")
    if row["text_at_s"] is None:
        problems.append("no paste was observed")
    if row["overlay_gone_s"] is None:
        problems.append("overlay never reported hidden")
    if not row["paste_before_overlay_left"]:
        problems.append(
            f"paste at {row['text_at_s']}s did not precede overlay hide at "
            f"{row['overlay_gone_s']}s"
        )
    if row["clipboard_after"] != EXPECTED_TEXT:
        problems.append(f"final clipboard is {row['clipboard_after']!r}")
    if problems:
        raise AssertionError(f"{label}: " + "; ".join(problems))


def preflight(app: Path) -> tuple[Path, Path]:
    if platform.system() != "Darwin":
        raise Skip("macOS only")
    if not (app / "Contents" / "MacOS" / "voicepaste").exists():
        raise Skip(f"bundle not found: {app}")
    if not shutil.which("swiftc"):
        raise Skip("swiftc is unavailable (install Xcode command line tools)")
    if not KEY_INJECTOR.exists() or not WINDOW_PROBE.exists():
        raise Skip("key injector or window probe source is missing")
    try:
        osascript('tell application "System Events" to get name of first process')
    except Skip as error:
        raise Skip(f"Automation/Accessibility grants are unavailable: {error}") from error
    if run(["pgrep", "-x", "TextEdit"]).stdout.strip() == "":
        run(["open", "-a", "TextEdit"])
        time.sleep(2.0)
    if run(["pgrep", "-x", "TextEdit"]).stdout.strip() == "":
        raise Skip("TextEdit is not available as a fullscreen target")
    return app, app


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, default=DEFAULT_APP)
    parser.add_argument("--no-restore", action="store_true",
                        help="leave VoicePaste stopped afterwards")
    parser.add_argument("--no-realtime-preview", action="store_true",
                        help="record with live preview off (weaker clipboard guard)")
    arguments = parser.parse_args()
    realtime_preview = not arguments.no_realtime_preview

    try:
        app = arguments.app.resolve()
        preflight(app)

        with tempfile.TemporaryDirectory(prefix="voicepaste-overlay-") as directory:
            workdir = Path(directory)
            injector = compile_swift(KEY_INJECTOR, workdir / "key_injector")
            probe = compile_swift(WINDOW_PROBE, workdir / "window_probe")
            fixture = write_fixture_wav(workdir / "fixture.wav")

            terminate_app()
            ensure_textedit_fullscreen(False)

            with FixtureServer(EXPECTED_TEXT) as server:
                config = write_config(workdir / "settings.json", server.port, realtime_preview)
                rows = []
                for label, fullscreen in (("windowed", False), ("fullscreen", True)):
                    row = record_once(label, fullscreen, app, config, fixture,
                                      injector, probe, workdir, realtime_preview)
                    assert_scenario(row)
                    rows.append(row)
                transcriptions = server.requests
                preview_chunks = server.preview_requests

            if transcriptions < len(rows):
                raise AssertionError(
                    f"expected at least {len(rows)} transcription requests, saw {transcriptions}"
                )
            if realtime_preview and preview_chunks < len(rows):
                raise AssertionError(
                    "live preview produced "
                    f"{preview_chunks} chunk(s) for {len(rows)} scenarios; the clipboard "
                    "guard did not exercise preview at all"
                )

        print(json.dumps(rows, indent=2, ensure_ascii=False))
        print(
            "PASS overlay-paste: clipboard untouched during recording, overlay visible "
            "over windowed and fullscreen Spaces, paste precedes overlay hide"
        )
        return 0
    except Skip as error:
        print(f"SKIP overlay-paste: {error}")
        return 0
    except (AssertionError, OSError, subprocess.SubprocessError) as error:
        print(f"FAIL overlay-paste: {error}", file=sys.stderr)
        return 1
    finally:
        terminate_app()
        if not arguments.no_restore:
            subprocess.run(["open", "-a", str(arguments.app)], check=False,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


if __name__ == "__main__":
    raise SystemExit(main())
