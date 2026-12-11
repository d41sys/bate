fn main() {
    // The page may call these commands and nothing else of the shell's.
    let manifest = tauri_build::AppManifest::new().commands(&[
        "send",
        "recv",
        "new_window",
        "start_dictation",
        "service_note",
        "set_badge",
        "notify_waiting",
        "pick_path",
        "set_quick_shortcut",
        "hide_quick",
        "open_in_bate",
        "window_version",
        "botfile_nonce",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("the shell's build configuration");
}
