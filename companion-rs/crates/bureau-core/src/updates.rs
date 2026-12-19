//! `bureau check-update`: what firmware GitHub has against what the board runs. It only looks:
//! nothing is downloaded, and the board is not asked or told anything. Nothing offers firmware to
//! the board by itself; `bureau update <bureau.bin>` sends an image a person chose.

use crate::releases::{self, Release, ReleaseError};
use crate::text::printable;
use crate::web::Web;

pub const ASSET_NAME: &str = "bureau.bin";
pub const RELEASES_REPO: &str = "Georgeos-Development-Good-Morning/Bureau";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// No release is published.
    None,
    /// The board runs the newest one, or a newer one.
    Current,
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

/// `[updates]` as `config::updates` reads it.
pub use crate::config::updates::UpdatesConfig as Settings;

/// The newest published release that carries the firmware.
pub async fn fetch_latest(get: &Web, repo: &str, token: &str) -> Result<Release, ReleaseError> {
    releases::latest(get, repo, token, &|name| name == ASSET_NAME, ASSET_NAME).await
}

/// Looks, and never touches the board. `available` when a strictly newer release exists.
pub async fn find(get: &Web, repo: &str, token: &str, board_version: Option<&str>) -> Outcome {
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
                "the board's version is unknown, so it can't be compared (the latest is {})",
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
    let m = format!("{} is available (the board runs {board})", rel.tag);
    outcome(Kind::Available, m, Some(rel))
}

/// How an available version gets onto the board.
fn install_hint() -> String {
    format!(
        "not installed: download bureau.bin from the release, then run `{} <bureau.bin>` (the board asks you first)",
        crate::command::run("update")
    )
}

/// What `bureau check-update` prints, and its exit code (1 only when the check failed).
pub fn report(
    repo: &str,
    board_version: Option<&str>,
    source: &str,
    out: &Outcome,
) -> (Vec<String>, i32) {
    let mut lines = vec![format!("releases from {repo}")];
    lines.push(match board_version {
        Some(v) => format!("board runs {} ({source})", printable(v, 32)),
        None => "board's version unknown (run the companion for a minute, or pass --board-version)"
            .into(),
    });
    lines.push(out.message.clone());
    if out.kind == Kind::Available {
        // Never `bureau update` with a made-up path: the person downloads the file themselves.
        lines.push(install_hint());
    }
    (lines, i32::from(out.kind == Kind::Failed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeReleases;

    fn github(tags: &[&str]) -> Web {
        tags.iter()
            .fold(FakeReleases::default(), |g, tag| {
                g.publish(tag, &[(ASSET_NAME, b"image")])
            })
            .web()
    }

    #[tokio::test]
    async fn each_way_a_check_can_end() {
        let g = github(&["v0.3.17", "v0.3.18"]);
        let o = find(&g, "o/r", "", Some("0.3.17")).await;
        assert_eq!(
            (o.kind, o.message.as_str()),
            (
                Kind::Available,
                "v0.3.18 is available (the board runs 0.3.17)"
            )
        );
        let o = find(&g, "o/r", "", Some("0.3.18")).await;
        assert_eq!(
            (o.kind, o.message.as_str()),
            (
                Kind::Current,
                "the board runs 0.3.18; the newest firmware release is v0.3.18"
            )
        );
        let o = find(&g, "o/r", "", Some("0.4.0")).await;
        assert_eq!(o.kind, Kind::Current, "never a downgrade");
        let o = find(&g, "o/r", "", None).await;
        assert_eq!(
            (o.kind, o.message.as_str()),
            (
                Kind::Failed,
                "the board's version is unknown, so it can't be compared (the latest is v0.3.18)"
            )
        );
        let o = find(&g, "o/r", "", Some("not-a-version")).await;
        assert_eq!(o.kind, Kind::Failed);
        let o = find(&FakeReleases::default().web(), "o/r", "", Some("0.3.17")).await;
        assert_eq!(
            (o.kind, o.message.as_str()),
            (Kind::None, "no releases yet")
        );
        let o = find(&g, "bad repo", "", Some("0.3.17")).await;
        assert_eq!(o.kind, Kind::Failed);
        assert!(
            o.message
                .starts_with("couldn't check for firmware: [updates] repo must be owner/name"),
            "{}",
            o.message
        );
    }

    #[test]
    fn the_report_says_what_there_is_and_how_to_install_it() {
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
        );
        assert_eq!(
            lines,
            [
                "releases from o/r",
                "board runs 0.3.17 (its last report to the companion)",
                "v0.3.18 is available (the board runs 0.3.17)",
                install_hint().as_str(),
            ]
        );
        assert_eq!(code, 0);
        let failed = Outcome {
            kind: Kind::Failed,
            message: "boom".into(),
            release: None,
        };
        let (lines, code) = report("o/r", None, "given", &failed);
        assert_eq!(
            lines[1],
            "board's version unknown (run the companion for a minute, or pass --board-version)"
        );
        assert_eq!((lines.len(), code), (3, 1));
    }
}
