//! `bureau check-update` (updates.py `find` and `check_update_main`): what firmware GitHub has
//! against what the board runs. Looks, and never touches the board or installs anything.
//!
//! Not in stage C: the companion's background offer to the board (updates.py `Updater.run`),
//! which belongs with the tray in M2. This reads `updates-state.json` (the versions a person
//! answered "Not now" to) so the two companions agree while both exist, and writes nothing.

use std::path::Path;

use serde_json::Value;

use crate::releases::{self, Get, Release, ReleaseError};
use crate::text::printable;

pub const ASSET_NAME: &str = "bureau.bin";
pub const STATE_FILE: &str = "updates-state.json";
/// The Python companion's state file is a few versions long; more than this isn't it.
const STATE_LIMIT: u64 = 16 * 1024;
pub const RELEASES_REPO: &str = "Georgeos-Development-Good-Morning/Bureau";

/// `none` no release, `current`, `declined`, `available`, `failed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    None,
    Current,
    Declined,
    Available,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub kind: Kind,
    pub message: String,
    pub release: Option<Release>,
}

fn outcome(kind: Kind, message: impl Into<String>, release: Option<Release>) -> Outcome {
    Outcome {
        kind,
        message: message.into(),
        release,
    }
}

/// The two `[updates]` settings the commands of stage C read (config.py `UpdatesConfig`; the
/// rest of the section is for the background offer, which is M2's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub repo: String,
    /// `firmware = false`: the companion never offers firmware to the board.
    pub firmware: bool,
}

impl Settings {
    pub fn from_config(cfg: &crate::config::Config) -> Self {
        let up = cfg.rest.get("updates").and_then(toml::Value::as_table);
        let truthy = |v: &toml::Value| match v {
            toml::Value::Boolean(b) => *b,
            toml::Value::Integer(n) => *n != 0,
            toml::Value::Float(f) => *f != 0.0,
            toml::Value::String(s) => !s.is_empty(),
            toml::Value::Array(a) => !a.is_empty(),
            toml::Value::Table(t) => !t.is_empty(),
            toml::Value::Datetime(_) => true,
        };
        Self {
            repo: match up.and_then(|t| t.get("repo")) {
                None => RELEASES_REPO.to_string(),
                Some(toml::Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
            },
            firmware: up.and_then(|t| t.get("firmware")).is_none_or(truthy),
        }
    }
}

/// Versions answered "Not now" to, by the Python companion's offer.
pub fn declined(dir: &Path, tag: &str) -> bool {
    crate::text::read_capped(&dir.join(STATE_FILE), STATE_LIMIT)
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| {
            v.get("declined")
                .and_then(Value::as_array)
                .map(|a| a.iter().any(|t| t == tag))
        })
        .unwrap_or(false)
}

/// The newest published release that carries the firmware.
pub async fn fetch_latest(get: &dyn Get, repo: &str, token: &str) -> Result<Release, ReleaseError> {
    releases::latest(get, repo, token, &|name| name == ASSET_NAME, ASSET_NAME).await
}

/// Looks, and never touches the board. `available` when a strictly newer release exists.
pub async fn find(
    get: &dyn Get,
    repo: &str,
    token: &str,
    board_version: Option<&str>,
    dir: &Path,
) -> Outcome {
    let rel = match fetch_latest(get, repo, token).await {
        Ok(r) => r,
        Err(ReleaseError::NoRelease(m)) => return outcome(Kind::None, m, None),
        Err(e) => {
            return outcome(
                Kind::Failed,
                format!(
                    "couldn't check for firmware: {}",
                    printable(&e.to_string(), 160)
                ),
                None,
            );
        }
    };
    let known = board_version.filter(|v| releases::parse_version(v).is_some());
    let Some(board) = known else {
        return outcome(
            Kind::Failed,
            format!(
                "the board's version is unknown, so nothing is offered (latest is {})",
                rel.tag
            ),
            Some(rel),
        );
    };
    if !releases::is_newer(Some(&rel.tag), Some(board)) {
        let m = format!(
            "the board runs {board}; the newest firmware release is {}",
            rel.tag
        );
        return outcome(Kind::Current, m, Some(rel));
    }
    if declined(dir, &rel.tag) {
        let m = format!("{} is available; you said Not now to it", rel.tag);
        return outcome(Kind::Declined, m, Some(rel));
    }
    let m = format!("{} is available (the board runs {board})", rel.tag);
    outcome(Kind::Available, m, Some(rel))
}

/// What `bureau check-update` prints, and its exit code (1 only when the check failed).
pub fn report(
    repo: &str,
    board_version: Option<&str>,
    source: &str,
    out: &Outcome,
    firmware_offers: bool,
) -> (Vec<String>, i32) {
    let mut lines = vec![format!("releases from {repo}")];
    lines.push(match board_version {
        Some(v) => format!("board runs {} ({source})", printable(v, 32)),
        None => "board's version unknown (run the companion for a minute, or pass --board-version)"
            .into(),
    });
    lines.push(out.message.clone());
    if out.kind == Kind::Available {
        lines.push(
            if firmware_offers {
                "not installed: the companion offers it to the board, and the board asks you first"
            } else {
                "not installed: [updates] firmware = false, so the companion won't offer it"
            }
            .into(),
        );
    }
    (lines, i32::from(out.kind == Kind::Failed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::releases::{Fetched, GetError};
    use std::collections::HashMap;
    use std::time::Duration;

    struct Fake(HashMap<String, Vec<u8>>);

    impl Get for Fake {
        fn get<'a>(
            &'a self,
            url: &'a str,
            _h: &'a [(&'a str, String)],
            _m: usize,
            _t: Duration,
        ) -> Fetched<'a> {
            let a = self.0.get(url).cloned();
            Box::pin(async move { a.ok_or(GetError::Status(404)) })
        }
    }

    const H: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    fn github(tags: &[&str]) -> Fake {
        let rels: Vec<Value> = tags
            .iter()
            .map(|t| {
                serde_json::json!({"tag_name": t, "assets": [{"name": "bureau.bin", "size": 5,
                    "browser_download_url": format!("https://github.com/o/r/releases/download/{t}/bureau.bin"),
                    "digest": format!("sha256:{H}")}]})
            })
            .collect();
        let mut m = HashMap::new();
        m.insert(
            "https://api.github.com/repos/o/r/releases?per_page=30".to_string(),
            serde_json::to_vec(&rels).unwrap(),
        );
        Fake(m)
    }

    #[tokio::test]
    async fn each_way_a_check_can_end() {
        let dir = tempfile::tempdir().unwrap();
        let g = github(&["v0.3.17", "v0.3.18"]);
        let o = find(&g, "o/r", "", Some("0.3.17"), dir.path()).await;
        assert_eq!(
            (o.kind, o.message.as_str()),
            (
                Kind::Available,
                "v0.3.18 is available (the board runs 0.3.17)"
            )
        );
        let o = find(&g, "o/r", "", Some("0.3.18"), dir.path()).await;
        assert_eq!(
            (o.kind, o.message.as_str()),
            (
                Kind::Current,
                "the board runs 0.3.18; the newest firmware release is v0.3.18"
            )
        );
        let o = find(&g, "o/r", "", Some("0.4.0"), dir.path()).await;
        assert_eq!(o.kind, Kind::Current, "never a downgrade");
        let o = find(&g, "o/r", "", None, dir.path()).await;
        assert_eq!(
            (o.kind, o.message.as_str()),
            (
                Kind::Failed,
                "the board's version is unknown, so nothing is offered (latest is v0.3.18)"
            )
        );
        let o = find(&g, "o/r", "", Some("not-a-version"), dir.path()).await;
        assert_eq!(o.kind, Kind::Failed);
        let o = find(&Fake(HashMap::new()), "o/r", "", Some("0.3.17"), dir.path()).await;
        assert_eq!(
            (o.kind, o.message.as_str()),
            (Kind::None, "no releases yet")
        );
        let o = find(&g, "bad repo", "", Some("0.3.17"), dir.path()).await;
        assert_eq!(o.kind, Kind::Failed);
        assert!(
            o.message
                .starts_with("couldn't check for firmware: [updates] repo must be owner/name"),
            "{}",
            o.message
        );
    }

    #[tokio::test]
    async fn a_version_the_owner_declined_is_not_offered_again() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(STATE_FILE),
            r#"{"declined": ["v0.3.18"], "asked": {"tag": "v0.3.18", "at": 1}}"#,
        )
        .unwrap();
        let o = find(&github(&["v0.3.18"]), "o/r", "", Some("0.3.17"), dir.path()).await;
        assert_eq!(
            (o.kind, o.message.as_str()),
            (
                Kind::Declined,
                "v0.3.18 is available; you said Not now to it"
            )
        );
        assert!(!declined(dir.path(), "v0.3.19"));
        std::fs::write(dir.path().join(STATE_FILE), "garbage").unwrap();
        assert!(!declined(dir.path(), "v0.3.18"));
    }

    #[test]
    fn a_state_file_over_the_cap_declines_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let big = format!(
            "{{\"declined\":[\"v0.3.18\"],\"pad\":\"{}\"}}",
            "x".repeat(STATE_LIMIT as usize)
        );
        std::fs::write(dir.path().join(STATE_FILE), big).unwrap();
        assert!(!declined(dir.path(), "v0.3.18"));
        std::fs::write(dir.path().join(STATE_FILE), r#"{"declined":["v0.3.18"]}"#).unwrap();
        assert!(declined(dir.path(), "v0.3.18"));
    }

    #[test]
    fn the_settings_default_to_this_projects_repo_and_firmware_offers_on() {
        let s = |text: &str| Settings::from_config(&crate::config::parse(text).unwrap());
        assert_eq!(
            s(""),
            Settings {
                repo: RELEASES_REPO.into(),
                firmware: true
            }
        );
        assert_eq!(
            s("[updates]
repo = \"me/mine\"
firmware = false
"),
            Settings {
                repo: "me/mine".into(),
                firmware: false
            }
        );
        assert!(
            s("[updates]
interval_h = 3
")
            .firmware
        );
        assert!(
            !s("[updates]
firmware = 0
")
            .firmware,
            "as Python's bool() reads it"
        );
        assert!(
            s("[updates]
firmware = \"no\"
")
            .firmware,
            "a non-empty string is truthy there too"
        );
        assert_eq!(
            s("[updates]
repo = 5
")
            .repo,
            "5",
            "an odd value is kept as text and refused as a repo later"
        );
    }

    #[test]
    fn the_report_reads_like_the_python_companion_s() {
        let rel = Some(Release {
            tag: "v1".into(),
            version: "1".into(),
            name: String::new(),
            url: String::new(),
            size: 0,
            sha256: None,
            api_url: String::new(),
            page: String::new(),
        });
        let avail = Outcome {
            kind: Kind::Available,
            message: "v0.3.18 is available (the board runs 0.3.17)".into(),
            release: rel,
        };
        let (lines, code) = report(
            "o/r",
            Some("0.3.17"),
            "its last report to the companion",
            &avail,
            true,
        );
        assert_eq!(
            lines,
            [
                "releases from o/r",
                "board runs 0.3.17 (its last report to the companion)",
                "v0.3.18 is available (the board runs 0.3.17)",
                "not installed: the companion offers it to the board, and the board asks you first",
            ]
        );
        assert_eq!(code, 0);
        let (lines, _) = report("o/r", Some("0.3.17"), "given", &avail, false);
        assert_eq!(
            lines[3],
            "not installed: [updates] firmware = false, so the companion won't offer it"
        );
        let failed = Outcome {
            kind: Kind::Failed,
            message: "boom".into(),
            release: None,
        };
        let (lines, code) = report("o/r", None, "given", &failed, true);
        assert_eq!(
            lines[1],
            "board's version unknown (run the companion for a minute, or pass --board-version)"
        );
        assert_eq!((lines.len(), code), (3, 1));
    }
}
