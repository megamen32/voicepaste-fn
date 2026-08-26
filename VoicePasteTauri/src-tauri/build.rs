fn main() {
    // `modifier_monitor` and `native_stt` are Swift/macOS helpers. Tauri's
    // `externalBin` list otherwise asks a Windows build to package matching
    // `.exe` files even though the Windows code path never invokes them.
    if std::env::var("TARGET")
        .map(|target| target.contains("windows"))
        .unwrap_or(false)
        && std::env::var_os("TAURI_CONFIG").is_none()
    {
        std::env::set_var("TAURI_CONFIG", r#"{"bundle":{"externalBin":[]}}"#);
    }
    tauri_build::build();
}
