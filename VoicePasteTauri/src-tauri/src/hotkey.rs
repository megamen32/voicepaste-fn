use crate::models::HotkeyKind;
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use tauri::{AppHandle, Emitter};

/// Manages the global hotkey registration.
/// On macOS, uses a Swift helper for modifier-only keys via CGEvent tap.
/// Uses Tauri's global-shortcut plugin for regular shortcuts (F13-F15).
pub struct HotkeyManager {
    registered_shortcut: Option<String>,
    #[cfg(target_os = "macos")]
    modifier_process: Arc<Mutex<Option<Child>>>,
    #[cfg(target_os = "macos")]
    automation_process: Arc<Mutex<Option<Child>>>,
}

impl HotkeyManager {
    pub fn new() -> Self {
        Self {
            registered_shortcut: None,
            #[cfg(target_os = "macos")]
            modifier_process: Arc::new(Mutex::new(None)),
            #[cfg(target_os = "macos")]
            automation_process: Arc::new(Mutex::new(None)),
        }
    }

    /// Register (or re-register) the global shortcut based on current settings.
    pub fn register(&mut self, app: &AppHandle, kind: HotkeyKind) -> Result<(), String> {
        self.register_with_custom(app, kind, None)
    }

    /// Register either a user-provided platform shortcut or a built-in
    /// template. Custom shortcuts are deliberately handled by Tauri's global
    /// shortcut backend on every platform, which is what Windows supports.
    pub fn register_with_custom(
        &mut self,
        app: &AppHandle,
        kind: HotkeyKind,
        custom_hotkey: Option<&str>,
    ) -> Result<(), String> {
        // Unregister previous shortcut
        self.unregister(app);

        // On macOS, for modifier-only keys, use the Swift helper
        #[cfg(target_os = "macos")]
        if custom_hotkey.is_none() && kind.needs_modifier_monitor() {
            return self.register_modifier_monitor(app, kind);
        }

        // For regular shortcuts (F13-F15), use Tauri's global-shortcut plugin
        use tauri_plugin_global_shortcut::GlobalShortcutExt;

        let shortcut_str = custom_hotkey.unwrap_or(kind.shortcut_str()).to_string();
        if shortcut_str.is_empty() {
            return Err("This hotkey template is macOS-only. Choose a custom shortcut such as CTRL+ALT+SPACE on Windows.".to_string());
        }

        let shortcut_for_callback = shortcut_str.clone();
        app.global_shortcut()
            .on_shortcut(shortcut_str.as_str(), move |app: &AppHandle, _shortcut, event| {
                use tauri_plugin_global_shortcut::ShortcutState;
                match event.state {
                    ShortcutState::Pressed => {
                        let app_for_event = app.clone();
                        let shortcut_for_log = shortcut_for_callback.clone();
                        let _ = app.run_on_main_thread(move || {
                            log::info!("Hotkey pressed: {}", shortcut_for_log);
                            let _ = app_for_event.emit("hotkey-pressed", ());
                        });
                    }
                    ShortcutState::Released => {
                        let app_for_event = app.clone();
                        let shortcut_for_log = shortcut_for_callback.clone();
                        let _ = app.run_on_main_thread(move || {
                            log::info!("Hotkey released: {}", shortcut_for_log);
                            let _ = app_for_event.emit("hotkey-released", ());
                        });
                    }
                }
            })
            .map_err(|e| format!("Failed to register shortcut '{}': {}", shortcut_str, e))?;

        self.registered_shortcut = Some(shortcut_str.clone());
        log::info!("Registered global shortcut: {}", shortcut_str);
        Ok(())
    }

    /// Unregister the current shortcut.
    pub fn unregister(&mut self, app: &AppHandle) {
        use tauri_plugin_global_shortcut::GlobalShortcutExt;
        if let Some(ref shortcut) = self.registered_shortcut {
            let _ = app.global_shortcut().unregister(shortcut.as_str());
            self.registered_shortcut = None;
        }

        #[cfg(target_os = "macos")]
        {
            let mut proc = self.modifier_process.lock().unwrap();
            if let Some(mut child) = proc.take() {
                let _ = child.kill();
                log::info!("Stopped modifier monitor process");
            }
        }
    }

    /// The dedicated automation shortcut is separate from the normal dictation
    /// shortcut so an existing hotkey can keep its normal paste behavior.
    #[cfg(target_os = "macos")]
    pub fn register_automation(&mut self, app: &AppHandle, enabled: bool) -> Result<(), String> {
        self.stop_automation_monitor();
        if !enabled {
            return Ok(());
        }
        self.register_modifier_monitor_for_events(
            app,
            "fn_control",
            "automation-hotkey-pressed",
            "automation-hotkey-released",
            &self.automation_process,
        )
    }

    #[cfg(not(target_os = "macos"))]
    pub fn register_automation(&mut self, _app: &AppHandle, enabled: bool) -> Result<(), String> {
        if enabled {
            return Err("Fn + Control automation is available on macOS only. Use a keyword trigger on this platform.".to_string());
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn stop_automation_monitor(&mut self) {
        let mut process = self.automation_process.lock().unwrap();
        if let Some(mut child) = process.take() {
            let _ = child.kill();
            log::info!("Stopped automation modifier monitor process");
        }
    }

    /// Register a modifier-only key using the Swift helper on macOS.
    #[cfg(target_os = "macos")]
    fn register_modifier_monitor(
        &mut self,
        app: &AppHandle,
        kind: HotkeyKind,
    ) -> Result<(), String> {
        let hotkey_str = kind.to_modifier_string();
        self.register_modifier_monitor_for_events(
            app,
            &hotkey_str,
            "hotkey-pressed",
            "hotkey-released",
            &self.modifier_process,
        )
    }

    #[cfg(target_os = "macos")]
    fn register_modifier_monitor_for_events(
        &self,
        app: &AppHandle,
        hotkey_str: &str,
        pressed_event: &'static str,
        released_event: &'static str,
        process: &Arc<Mutex<Option<Child>>>,
    ) -> Result<(), String> {
        let helper_path = modifier_monitor_path()?;

        log::info!(
            "Starting modifier monitor for {} at {:?}",
            hotkey_str,
            helper_path
        );

        // Spawn the Swift helper process
        let mut child = Command::new(&helper_path)
            .arg(hotkey_str)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to start modifier monitor: {}", e))?;

        // Read stdout in a separate thread
        let stdout = child.stdout.take().ok_or("Failed to capture stdout")?;
        let app_clone = app.clone();

        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                if let Ok(line) = line {
                    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&line) {
                        let event_type = json["type"].as_str().unwrap_or("");
                        let key = json["key"].as_str().unwrap_or("");

                        match event_type {
                            "info" => {
                                log::info!(
                                    "[ModifierMonitor] {}",
                                    json["message"].as_str().unwrap_or("")
                                );
                            }
                            "error" => {
                                let message = json["message"]
                                    .as_str()
                                    .unwrap_or("Modifier monitor error")
                                    .to_string();
                                log::error!("[ModifierMonitor] {}", message);
                                let app_for_event = app_clone.clone();
                                let _ = app_clone.run_on_main_thread(move || {
                                    let _ = app_for_event.emit("hotkey-error", message);
                                });
                            }
                            "pressed" => {
                                log::info!("Modifier pressed: {}", key);
                                let app_for_event = app_clone.clone();
                                let _ = app_clone.run_on_main_thread(move || {
                                    let _ = app_for_event.emit(pressed_event, ());
                                });
                            }
                            "released" => {
                                log::info!("Modifier released: {}", key);
                                let app_for_event = app_clone.clone();
                                let _ = app_clone.run_on_main_thread(move || {
                                    let _ = app_for_event.emit(released_event, ());
                                });
                            }
                            "suppressed" => {
                                log::info!(
                                    "Modifier tap suppressed: {} (reason: {})",
                                    key,
                                    json["reason"].as_str().unwrap_or("")
                                );
                            }
                            _ => {}
                        }
                    }
                }
            }
        });

        // Store the child process
        let mut proc = process.lock().unwrap();
        *proc = Some(child);

        log::info!("Modifier monitor started for {}", hotkey_str);
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn modifier_monitor_path() -> Result<std::path::PathBuf, String> {
    let exe_path = std::env::current_exe().map_err(|error| error.to_string())?;
    let app_dir = exe_path
        .parent()
        .ok_or_else(|| "Could not find VoicePaste executable directory".to_string())?;
    let bundled_path = app_dir.join("modifier_monitor");
    if bundled_path.exists() {
        return Ok(bundled_path);
    }
    Ok(std::path::PathBuf::from("modifier_monitor"))
}

/// Read TCC permissions from the bundled helper itself. It has the same
/// signed app identity that owns the event tap; using `swift -e` here would
/// inspect the command-line compiler process instead of VoicePaste.app.
#[cfg(target_os = "macos")]
pub fn macos_permissions() -> Value {
    let mut permissions = modifier_monitor_path()
        .ok()
        .and_then(|path| Command::new(path).arg("--permissions").output().ok())
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice(&output.stdout).ok())
        .unwrap_or_else(|| {
            serde_json::json!({
                "microphone": false,
                "speech_recognition": false,
                "accessibility": false,
                "input_monitoring": false,
            })
        });
    if let Some(app_permissions) = crate::native_stt::app_permission_statuses() {
        for name in ["microphone", "accessibility", "speech_recognition"] {
            if let Some(value) = app_permissions[name].as_bool() {
                permissions[name] = Value::Bool(value);
            }
        }
    }
    permissions
}

/// Ask macOS for permissions that have not yet been decided. Already denied
/// permissions remain denied; macOS then directs the user to System Settings.
#[cfg(target_os = "macos")]
pub fn request_macos_permissions(include_speech: bool) -> Value {
    if let Ok(path) = modifier_monitor_path() {
        let mut command = Command::new(path);
        command.arg("--request-permissions");
        if include_speech {
            command.arg("--include-speech");
        }
        // macOS permission prompts can remain open indefinitely. Never wait
        // for that helper from the Settings command: doing so freezes the UI
        // exactly when the user needs to see and accept the prompt. The helper
        // owns the request; callers refresh the status afterwards.
        let _ = command.spawn();
    }
    macos_permissions()
}

#[cfg(not(target_os = "macos"))]
pub fn request_macos_permissions(_include_speech: bool) -> Value {
    serde_json::json!({
        "microphone": true,
        "speech_recognition": true,
        "accessibility": true,
        "input_monitoring": true,
    })
}

#[cfg(not(target_os = "macos"))]
pub fn macos_permissions() -> Value {
    request_macos_permissions(false)
}

impl HotkeyKind {
    /// Check if this hotkey needs the modifier monitor on macOS.
    #[cfg(target_os = "macos")]
    pub fn needs_modifier_monitor(&self) -> bool {
        self.is_macos_only_modifier() || matches!(self, HotkeyKind::CapsLock)
    }

    /// Convert to the string format expected by the Swift helper.
    #[cfg(target_os = "macos")]
    pub fn to_modifier_string(&self) -> String {
        match self {
            HotkeyKind::Fn => "fn".to_string(),
            HotkeyKind::RightOption => "right_option".to_string(),
            HotkeyKind::RightControl => "right_control".to_string(),
            HotkeyKind::RightCommand => "right_command".to_string(),
            HotkeyKind::RightShift => "right_shift".to_string(),
            HotkeyKind::CapsLock => "caps_lock".to_string(),
            _ => "".to_string(),
        }
    }
}
