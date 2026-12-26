fn main() {
    // Listing the commands makes Tauri generate a permission for each one, so a window can only
    // call what its capability file grants.
    let commands = tauri_build::AppManifest::new().commands(&[
        "snapshot",
        "ui_ready",
        "dismiss",
        "snooze",
        "open_event",
        "refresh",
        "clear_events",
        "quick_add",
        "open_window",
        "close_window",
        "composed",
        "get_settings",
        "save_settings",
        "get_account",
        "import_client",
        "open_setup_page",
        "sign_in",
        "cancel_sign_in",
        "sign_out",
        "update_calendar",
        "add_calendar",
        "remove_calendar",
        "list_sounds",
        "pick_sound",
        "test_sound",
        "list_voices",
        "test_voice",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands))
        .expect("tauri build script failed");
}
