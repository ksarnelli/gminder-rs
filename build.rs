use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| text.trim().to_owned())
}

/// Records which commit this is, for the About page. Empty when built without git.
fn record_build() {
    // The log gains a line with every commit and checkout.
    if let Some(log) = git(&["rev-parse", "--git-path", "logs/HEAD"]) {
        println!("cargo:rerun-if-changed={log}");
    }
    for path in ["src", "ui", "icons", "Cargo.toml", "Cargo.lock"] {
        println!("cargo:rerun-if-changed={path}");
    }
    let mut build =
        git(&["log", "-1", "--format=%h, %cd", "--date=format:%b %d %Y"]).unwrap_or_default();
    if git(&["status", "--porcelain"]).is_some_and(|changes| !changes.is_empty()) {
        build += ", with uncommitted changes";
    }
    println!("cargo:rustc-env=GMINDER_BUILD={build}");
}

fn main() {
    record_build();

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
