//! What an installed Bureau is known by on this computer: names that the tray app, the installer
//! script (`installer/bureau.nsi`) and its helper commands (`bureau-cli stop-app`, `shortcut`)
//! must agree on, and closing the running app before its files are replaced or removed.

use std::path::Path;

/// "Start when I sign in": the app's value in the per-user Run key.
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE: &str = "Bureau";
/// The AppUserModelID the Start menu shortcut carries, so toasts show under the app's name.
pub const APP_USER_MODEL_ID: &str = "dev.bureau.companion";
/// The title of the tray's hidden window, which the installer closes.
pub const TRAY_WINDOW_TITLE: &str = "BureauCompanionTray";

#[derive(Debug, PartialEq, Eq)]
pub enum StopResult {
    /// It was running and has ended.
    Stopped,
    NotRunning,
    /// It was asked to close and didn't (or couldn't be asked): why.
    StillRunning(String),
}

/// Closes the tray of the app at `exe` (and only that exe: a window of the same title that
/// belongs to another program is never touched).
pub trait AppStopper {
    fn stop(&self, exe: &Path) -> StopResult;
}

/// `a` and `b` name the same place: `\` and `/` alike, no trailing separator, any case.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_the_same_however_its_path_is_written() {
        let same = |a: &str, b: &str| same_path(Path::new(a), Path::new(b));
        assert!(same(r"C:\A\Bureau.exe", "c:/a/bureau.EXE"));
        assert!(same(r"C:\A\", r"C:\a"));
        assert!(!same(r"C:\A\Bureau.exe", r"C:\A2\Bureau.exe"));
    }
}
