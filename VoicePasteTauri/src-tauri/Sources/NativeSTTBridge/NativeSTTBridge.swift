import Foundation
import NativeSTT
import Speech
import Darwin
import AppKit
import ApplicationServices
import AVFoundation

private func authorizationCode(_ status: SFSpeechRecognizerAuthorizationStatus) -> Int32 {
    switch status {
    case .authorized: return 1
    case .denied: return 0
    case .restricted: return -2
    case .notDetermined: return -1
    @unknown default: return -3
    }
}

@_cdecl("voicepaste_native_speech_status")
public func voicepaste_native_speech_status() -> Int32 {
    authorizationCode(SFSpeechRecognizer.authorizationStatus())
}

@_cdecl("voicepaste_native_request_speech")
public func voicepaste_native_request_speech() -> Int32 {
    // The callback is delivered by the app run loop.  Returning immediately
    // keeps the Settings webview responsive while macOS presents its prompt.
    SFSpeechRecognizer.requestAuthorization { _ in }
    return authorizationCode(SFSpeechRecognizer.authorizationStatus())
}

@_cdecl("voicepaste_native_transcribe")
public func voicepaste_native_transcribe(
    _ wav: UnsafePointer<CChar>, _ locale: UnsafePointer<CChar>
) -> UnsafeMutablePointer<CChar>? {
    let wavPath = String(cString: wav)
    let localeValue = String(cString: locale)
    let semaphore = DispatchSemaphore(value: 0)
    var payload: [String: String] = ["type": "error", "code": "timeout", "message": "native speech timed out"]
    Task {
        do {
            let text = try await NativeSTTService().recognize(wavPath: wavPath, locale: localeValue)
            payload = ["type": "result", "text": text]
        } catch let error as NativeSTTService.RecognitionError {
            payload = ["type": "error", "code": String(describing: error), "message": error.localizedDescription]
        } catch {
            payload = ["type": "error", "code": "internal_error", "message": error.localizedDescription]
        }
        semaphore.signal()
    }
    _ = semaphore.wait(timeout: .now() + 35)
    guard let data = try? JSONSerialization.data(withJSONObject: payload), let value = String(data: data, encoding: .utf8) else { return nil }
    return strdup(value)
}

@_cdecl("voicepaste_native_free")
public func voicepaste_native_free(_ pointer: UnsafeMutablePointer<CChar>?) {
    if let pointer { free(pointer) }
}

@_cdecl("voicepaste_native_accessibility_status")
public func voicepaste_native_accessibility_status() -> Int32 {
    AXIsProcessTrusted() ? 1 : 0
}

@_cdecl("voicepaste_native_request_accessibility")
public func voicepaste_native_request_accessibility() -> Int32 {
    let options = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
    return AXIsProcessTrustedWithOptions(options) ? 1 : 0
}

@_cdecl("voicepaste_native_microphone_status")
public func voicepaste_native_microphone_status() -> Int32 {
    AVCaptureDevice.authorizationStatus(for: .audio) == .authorized ? 1 : 0
}

@_cdecl("voicepaste_native_request_microphone")
public func voicepaste_native_request_microphone() -> Int32 {
    if AVCaptureDevice.authorizationStatus(for: .audio) == .authorized { return 1 }
    AVCaptureDevice.requestAccess(for: .audio) { _ in }
    return 0
}

/// Paste from inside the VoicePaste process.  Launching a separate helper for
/// this makes macOS evaluate the helper's TCC identity instead of the app the
/// person already authorised, so keep NSPasteboard and CGEvent in-process.
@_cdecl("voicepaste_native_paste")
public func voicepaste_native_paste(
    _ value: UnsafePointer<CChar>, _ targetPID: Int32
) -> Int32 {
    guard AXIsProcessTrusted() else { return 4 }
    let text = String(cString: value).trimmingCharacters(in: .whitespacesAndNewlines)
    guard !text.isEmpty else { return 2 }

    let pasteboard = NSPasteboard.general
    pasteboard.clearContents()
    guard pasteboard.setString(text, forType: .string) else { return 3 }

    // The app that owned focus when recording started must be frontmost before
    // Cmd+V is posted: an inactive app silently drops it. The overlay no longer
    // activates VoicePaste, so this is normally already true and the wait is a
    // no-op; activating here covers a target the person switched away from
    // while transcription ran. Paste anyway when activation cannot be
    // confirmed — postToPid still addresses the intended app.
    if targetPID > 0, let target = NSRunningApplication(processIdentifier: pid_t(targetPID)) {
        if NSWorkspace.shared.frontmostApplication?.processIdentifier != pid_t(targetPID) {
            if #available(macOS 14.0, *) {
                target.activate()
            } else {
                target.activate(options: [.activateIgnoringOtherApps])
            }
            let deadline = Date().addingTimeInterval(0.5)
            while Date() < deadline,
                  NSWorkspace.shared.frontmostApplication?.processIdentifier != pid_t(targetPID) {
                usleep(25_000)
            }
        }
        // Let the focused editor restore its first responder before the paste
        // keystroke. TextEdit is ready in ~80 ms; Electron apps are not.
        usleep(150_000)
    } else {
        usleep(80_000)
    }

    let source = CGEventSource(stateID: .combinedSessionState)
    let keyDown = CGEvent(keyboardEventSource: source, virtualKey: 0x09, keyDown: true)
    let keyUp = CGEvent(keyboardEventSource: source, virtualKey: 0x09, keyDown: false)
    keyDown?.flags = .maskCommand
    keyUp?.flags = .maskCommand
    if targetPID > 0 {
        keyDown?.postToPid(pid_t(targetPID))
        keyUp?.postToPid(pid_t(targetPID))
    } else {
        keyDown?.post(tap: .cghidEventTap)
        keyUp?.post(tap: .cghidEventTap)
    }
    return 0
}
