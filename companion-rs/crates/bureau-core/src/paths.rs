//! Where Bureau keeps its files: the same folder as the Python companion.

use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    MacOs,
    Linux,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        }
    }
}

/// `$BUREAU_CONFIG_DIR`, else `%APPDATA%\bureau` (Windows), `~/Library/Application Support/bureau`
/// (macOS), `$XDG_CONFIG_HOME/bureau` or `~/.config/bureau` (Linux).
pub fn config_dir() -> PathBuf {
    config_dir_from(|name| std::env::var_os(name), Os::current())
}

/// `config_dir` over any environment, so the rules can be tested without touching the real one.
/// An empty variable counts as unset.
pub fn config_dir_from(get: impl Fn(&str) -> Option<OsString>, os: Os) -> PathBuf {
    let var = |name: &str| get(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = var("BUREAU_CONFIG_DIR") {
        return dir;
    }
    let home = || {
        let (first, second) = if os == Os::Windows {
            ("USERPROFILE", "HOME")
        } else {
            ("HOME", "USERPROFILE")
        };
        var(first).or_else(|| var(second)).unwrap_or_default()
    };
    match os {
        Os::Windows => var("APPDATA")
            .unwrap_or_else(|| home().join("AppData").join("Roaming"))
            .join("bureau"),
        Os::MacOs => home()
            .join("Library")
            .join("Application Support")
            .join("bureau"),
        Os::Linux => var("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home().join(".config"))
            .join("bureau"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::Path;

    fn dir(env: &[(&str, &str)], os: Os) -> PathBuf {
        let map: HashMap<String, OsString> = env
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        config_dir_from(|name| map.get(name).cloned(), os)
    }

    #[test]
    fn override_wins_and_empty_override_is_ignored() {
        let env = [("BUREAU_CONFIG_DIR", "/x/y"), ("HOME", "/h")];
        assert_eq!(dir(&env, Os::Linux), Path::new("/x/y"));
        let env = [("BUREAU_CONFIG_DIR", ""), ("HOME", "/h")];
        assert_eq!(dir(&env, Os::Linux), Path::new("/h/.config/bureau"));
    }

    #[test]
    fn windows_uses_appdata_then_userprofile() {
        let env = [
            ("APPDATA", "C:/Users/me/AppData/Roaming"),
            ("USERPROFILE", "C:/Users/me"),
        ];
        assert_eq!(
            dir(&env, Os::Windows),
            Path::new("C:/Users/me/AppData/Roaming/bureau")
        );
        let env = [("USERPROFILE", "C:/Users/me"), ("HOME", "/msys/home")];
        assert_eq!(
            dir(&env, Os::Windows),
            Path::new("C:/Users/me/AppData/Roaming/bureau")
        );
        let env = [("APPDATA", ""), ("USERPROFILE", "C:/Users/me")];
        assert_eq!(
            dir(&env, Os::Windows),
            Path::new("C:/Users/me/AppData/Roaming/bureau")
        );
    }

    #[test]
    fn macos_uses_application_support() {
        assert_eq!(
            dir(&[("HOME", "/Users/me")], Os::MacOs),
            Path::new("/Users/me/Library/Application Support/bureau")
        );
    }

    #[test]
    fn linux_uses_xdg_when_set() {
        let env = [("XDG_CONFIG_HOME", "/xdg"), ("HOME", "/h")];
        assert_eq!(dir(&env, Os::Linux), Path::new("/xdg/bureau"));
        let env = [("XDG_CONFIG_HOME", ""), ("HOME", "/h")];
        assert_eq!(dir(&env, Os::Linux), Path::new("/h/.config/bureau"));
        assert_eq!(
            dir(&[("HOME", "/h")], Os::Linux),
            Path::new("/h/.config/bureau")
        );
    }
}
