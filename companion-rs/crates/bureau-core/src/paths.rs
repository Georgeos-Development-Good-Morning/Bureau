//! Where Bureau keeps its files: the same folder as the Python companion.

use std::path::PathBuf;

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// `$BUREAU_CONFIG_DIR`, else `%APPDATA%\bureau` (Windows), `~/Library/Application Support/bureau`
/// (macOS), `$XDG_CONFIG_HOME/bureau` or `~/.config/bureau` (Linux).
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("BUREAU_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    if cfg!(windows) {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join("AppData").join("Roaming"));
        return base.join("bureau");
    }
    if cfg!(target_os = "macos") {
        return home()
            .join("Library")
            .join("Application Support")
            .join("bureau");
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
        .join("bureau")
}
