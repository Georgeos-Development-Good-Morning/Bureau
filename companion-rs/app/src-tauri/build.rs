fn main() {
    // The files in capabilities/, for tests/replies.rs (a test exe can be run where the source
    // folder is not, so it can't list the folder itself).
    println!("cargo:rerun-if-changed=capabilities");
    let mut files: Vec<String> = std::fs::read_dir("capabilities")
        .expect("the capabilities folder")
        .map(|e| {
            e.expect("a directory entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    files.sort();
    println!(
        "cargo:rustc-env=BUREAU_CAPABILITY_FILES={}",
        files.join(",")
    );
    // The only commands the web view may call; each gets an `allow-<name>` permission that
    // capabilities/settings.json grants to the settings window, and nothing else is reachable.
    let app = tauri_build::AppManifest::new().commands(&[
        "get_status",
        "get_settings",
        "set_setting",
        "set_light_layout",
        "review_light_layout",
        "check_update_now",
        "set_secret",
        "get_config",
        "set_paused",
        "rescan_lights",
        "open_log_folder",
        "open_config_file",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(app))
        .expect("build the Tauri resources");
}
