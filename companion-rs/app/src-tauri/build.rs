fn main() {
    // The only commands the web view may call; each gets an `allow-<name>` permission that
    // capabilities/settings.json grants to the settings window, and nothing else is reachable.
    let app = tauri_build::AppManifest::new().commands(&[
        "get_status",
        "get_settings",
        "set_setting",
        "check_update_now",
        "set_secret",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(app))
        .expect("build the Tauri resources");
}
