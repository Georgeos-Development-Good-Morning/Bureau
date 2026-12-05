//! `[updates]`: where releases come from and whether firmware is offered to the board
//! (config.py `UpdatesConfig`; the rest of the section is for the background offer, M2's).

use crate::updates::RELEASES_REPO;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatesConfig {
    pub repo: String,
    /// `firmware = false`: the companion never offers firmware to the board.
    pub firmware: bool,
}

impl UpdatesConfig {
    pub fn from_config(cfg: &super::Config) -> Self {
        cfg.updates()
    }
}

/// Python's `bool(x)`: what `firmware = ...` means, whatever its type. The settings window shows
/// this same value, so `firmware = 0.0` or `firmware = []` reads as off in both.
pub fn truthy(v: &toml::Value) -> bool {
    match v {
        toml::Value::Boolean(b) => *b,
        toml::Value::Integer(n) => *n != 0,
        toml::Value::Float(f) => *f != 0.0,
        toml::Value::String(s) => !s.is_empty(),
        toml::Value::Array(a) => !a.is_empty(),
        toml::Value::Table(t) => !t.is_empty(),
        toml::Value::Datetime(_) => true,
    }
}

/// The section. Never fails: a missing key is its default, an odd `repo` is kept as text (and
/// refused as a repository where it is used).
pub fn read(rest: &toml::Table) -> UpdatesConfig {
    let up = rest.get("updates").and_then(toml::Value::as_table);
    UpdatesConfig {
        repo: match up.and_then(|t| t.get("repo")) {
            None => RELEASES_REPO.to_string(),
            // Trimmed, as the GitHub section's firmware tile reads the same key.
            Some(toml::Value::String(s)) => s.trim().to_string(),
            Some(other) => other.to_string(),
        },
        firmware: up.and_then(|t| t.get("firmware")).is_none_or(truthy),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> UpdatesConfig {
        crate::config::parse(text).unwrap().updates()
    }

    #[test]
    fn the_settings_default_to_this_projects_repo_and_firmware_offers_on() {
        assert_eq!(
            s(""),
            UpdatesConfig {
                repo: RELEASES_REPO.into(),
                firmware: true
            }
        );
        assert_eq!(
            s("[updates]\nrepo = \"me/mine\"\nfirmware = false\n"),
            UpdatesConfig {
                repo: "me/mine".into(),
                firmware: false
            }
        );
        assert!(s("[updates]\ninterval_h = 3\n").firmware);
        assert_eq!(
            s("[updates]\nrepo = 5\n").repo,
            "5",
            "an odd value is kept as text and refused as a repo later"
        );
    }

    #[test]
    fn firmware_is_read_as_pythons_bool() {
        for (value, on) in [
            ("true", true),
            ("false", false),
            ("0", false),
            ("2", true),
            ("0.0", false),
            ("0.5", true),
            ("\"\"", false),
            ("\"no\"", true),
            ("[]", false),
            ("[1]", true),
            ("{}", false),
            ("1979-05-27", true),
        ] {
            assert_eq!(
                s(&format!("[updates]\nfirmware = {value}\n")).firmware,
                on,
                "{value}"
            );
        }
    }
}
