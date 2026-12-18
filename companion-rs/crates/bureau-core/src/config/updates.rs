//! `[updates]`: where releases come from. `repo` is the only key read. Older files may also have
//! `firmware`, `interval_h`, `companion` or `signing_pubkey`, written for a background offer of
//! board firmware that was never built; they are ignored, whatever they hold.

use crate::updates::RELEASES_REPO;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatesConfig {
    pub repo: String,
}

impl UpdatesConfig {
    pub fn from_config(cfg: &super::Config) -> Self {
        cfg.updates()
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> UpdatesConfig {
        crate::config::parse(text).unwrap().updates()
    }

    #[test]
    fn the_repository_defaults_to_this_projects_and_is_kept_as_written() {
        assert_eq!(s("").repo, RELEASES_REPO);
        assert_eq!(s("[updates]\nrepo = \" me/mine \"\n").repo, "me/mine");
        assert_eq!(
            s("[updates]\nrepo = 5\n").repo,
            "5",
            "an odd value is kept as text and refused as a repo later"
        );
    }
}
