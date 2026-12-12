//! `bureau check-update` (updates.py `find` and `check_update_main`): what firmware GitHub has
//! against what the board runs. Looks, and never touches the board or installs anything.
//!
//! Not in stage C: the companion's background offer to the board (updates.py `Updater.run`),
//! which belongs with the tray in M2. This reads `updates-state.json` (the versions a person
//! answered "Not now" to, through `update_state`) and writes nothing.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::firmware_signature::{self, SignatureError};
use crate::ota::{self, ImageProblem};
use crate::releases::{self, Release, ReleaseError};
use crate::text::printable;
use crate::update_state;
use crate::web::Web;

pub const ASSET_NAME: &str = "bureau.bin";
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

/// `[updates]` as the commands of stage C read it (`config::updates`).
pub use crate::config::updates::UpdatesConfig as Settings;

/// Versions answered "Not now" to, by the Python companion's offer.
pub fn declined(dir: &Path, tag: &str) -> bool {
    update_state::read(dir, update_state::FIRMWARE_FILE)
        .get("declined")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|t| t == tag))
}

/// The newest published release that carries the firmware.
pub async fn fetch_latest(get: &Web, repo: &str, token: &str) -> Result<Release, ReleaseError> {
    releases::latest(get, repo, token, &|name| name == ASSET_NAME, ASSET_NAME).await
}

/// How long downloading a release's image may take.
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);

/// Why a release's image is not sent to the board.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    #[error("couldn't download the firmware: {0}")]
    Download(ReleaseError),
    #[error("not sent to the board: the downloaded file {0}")]
    Image(ImageProblem),
    #[error("not sent to the board: {0}")]
    Signature(SignatureError),
    #[error("not sent to the board: release {release} holds firmware {}", image.as_deref().unwrap_or("of no known version"))]
    Version {
        release: String,
        image: Option<String>,
    },
}

/// A firmware image from GitHub that passed every check of [`download_image`]. Only this type
/// comes out of a download, so code that sends a GitHub image can ask for it and can't be handed
/// unchecked bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedImage(Vec<u8>);

impl VerifiedImage {
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

/// The release's firmware image, downloaded and checked: GitHub's size and digest, that it is
/// firmware, and that it is signed with Bureau's release key ([`firmware_signature`], the key's
/// digest compiled in). The only way an image from GitHub reaches a board: unlike an image a
/// person chose from their own disk (`bureau update <file>`, unsigned developer images allowed),
/// one found online is never sent unsigned or signed with another key.
/// The image must also say it is the release's version: a valid signature proves who signed it,
/// not which build, so an older signed image put under a newer tag is refused.
pub async fn download_image(
    get: &Web,
    rel: &Release,
    token: &str,
) -> Result<VerifiedImage, FetchError> {
    download_image_pinned(get, rel, token, firmware_signature::PINNED_KEY_SHA256).await
}

/// [`download_image`] with the pin given (tests; not public, so no caller picks its own pin).
pub(crate) async fn download_image_pinned(
    get: &Web,
    rel: &Release,
    token: &str,
    pin: Option<&str>,
) -> Result<VerifiedImage, FetchError> {
    // Refused before anything is downloaded: without a pin nothing could be trusted.
    let pin = firmware_signature::parse_pin(pin).map_err(FetchError::Signature)?;
    let image = releases::download(get, rel, token, ota::SLOT_BYTES, DOWNLOAD_TIMEOUT)
        .await
        .map_err(FetchError::Download)?;
    ota::check_image(&image).map_err(FetchError::Image)?;
    firmware_signature::verify(&image, &pin).map_err(FetchError::Signature)?;
    let version = ota::image_version(&image);
    if version.as_deref() != Some(rel.version.as_str()) {
        return Err(FetchError::Version {
            release: rel.tag.clone(),
            image: version,
        });
    }
    Ok(VerifiedImage(image))
}

/// Looks, and never touches the board. `available` when a strictly newer release exists.
pub async fn find(
    get: &Web,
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
    use crate::update_state::{FIRMWARE_FILE as STATE_FILE, LIMIT as STATE_LIMIT};
    use crate::web::{WebError, WebGet};
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;

    struct Fake(HashMap<String, Vec<u8>>);

    impl WebGet for Fake {
        fn get(
            &self,
            url: &str,
            _h: &[(&str, &str)],
            _m: usize,
            _t: Duration,
        ) -> Result<Vec<u8>, WebError> {
            self.0.get(url).cloned().ok_or(WebError::Status(404))
        }
    }

    const H: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    fn github(tags: &[&str]) -> Web {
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
        Arc::new(Fake(m))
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
        let o = find(
            &(Arc::new(Fake(HashMap::new())) as Web),
            "o/r",
            "",
            Some("0.3.17"),
            dir.path(),
        )
        .await;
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

    const SIGNED_A: &[u8] =
        include_bytes!("../tests/fixtures/firmware_signature/test-key-a-signed.bin");
    const SIGNED_B: &[u8] =
        include_bytes!("../tests/fixtures/firmware_signature/test-key-b-signed.bin");
    const KEY_A: &str = "e7b15803f05c3e4833c70023fc55429bb8205ac52ddb491d21e6ad242bf730ab";

    /// A release whose bureau.bin is `bytes`, served by a fake GitHub.
    fn served(bytes: &[u8]) -> (Web, Release) {
        let url = "https://github.com/o/r/releases/download/v9.9.1/bureau.bin".to_string();
        let rel = Release {
            tag: "v9.9.1".into(),
            version: "9.9.1".into(),
            name: ASSET_NAME.into(),
            url: url.clone(),
            size: bytes.len() as u64,
            sha256: Some(ota::sha256_hex(bytes)),
            api_url: String::new(),
            page: String::new(),
        };
        let mut m = HashMap::new();
        m.insert(url, bytes.to_vec());
        (Arc::new(Fake(m)), rel)
    }

    #[tokio::test]
    async fn an_image_from_github_is_sent_only_when_signed_with_the_pinned_key() {
        let (g, rel) = served(SIGNED_A);
        assert_eq!(
            download_image_pinned(&g, &rel, "", Some(KEY_A))
                .await
                .map(VerifiedImage::into_bytes)
                .as_deref(),
            Ok(SIGNED_A)
        );
        // Signed, but not the release's version (an older signed build under a newer tag).
        let (g, mut older) = served(SIGNED_A);
        older.tag = "v9.9.2".into();
        older.version = "9.9.2".into();
        let e = download_image_pinned(&g, &older, "", Some(KEY_A))
            .await
            .unwrap_err();
        assert_eq!(
            e,
            FetchError::Version {
                release: "v9.9.2".into(),
                image: Some("9.9.1".into())
            }
        );
        assert_eq!(
            e.to_string(),
            "not sent to the board: release v9.9.2 holds firmware 9.9.1"
        );
        // Signed by someone else: GitHub's digest matches, the key doesn't.
        let (g, rel) = served(SIGNED_B);
        let e = download_image_pinned(&g, &rel, "", Some(KEY_A))
            .await
            .unwrap_err();
        assert!(
            matches!(e, FetchError::Signature(SignatureError::WrongKey { .. })),
            "{e}"
        );
        assert!(e.to_string().starts_with("not sent to the board: "), "{e}");
        // Unsigned: a developer image is fine from disk, never from GitHub.
        let unsigned = &SIGNED_A[..SIGNED_A.len() - firmware_signature::SECTOR];
        let (g, rel) = served(unsigned);
        assert_eq!(
            download_image_pinned(&g, &rel, "", Some(KEY_A)).await,
            Err(FetchError::Signature(SignatureError::Unsigned))
        );
        // Not firmware at all.
        let (g, rel) = served(b"MZ not firmware");
        assert_eq!(
            download_image_pinned(&g, &rel, "", Some(KEY_A)).await,
            Err(FetchError::Image(ImageProblem::NotFirmware))
        );
        // A build without the pin downloads nothing: there is no fetch for the fake to answer.
        let (g, rel) = served(SIGNED_A);
        let empty: Web = Arc::new(Fake(HashMap::new()));
        for pin in [None, Some("")] {
            let e = download_image_pinned(&empty, &rel, "", pin)
                .await
                .unwrap_err();
            assert_eq!(e, FetchError::Signature(SignatureError::NoPin));
            assert!(
                e.to_string().contains("BUREAU_SIGNING_PUBKEY_SHA256"),
                "{e}"
            );
        }
        assert_eq!(
            download_image_pinned(&g, &rel, "", Some("not hex")).await,
            Err(FetchError::Signature(SignatureError::BadPin))
        );
        // GitHub's own digest still counts first.
        let mut wrong = rel.clone();
        wrong.sha256 = Some(H.into());
        assert!(matches!(
            download_image_pinned(&g, &wrong, "", Some(KEY_A)).await,
            Err(FetchError::Download(_))
        ));
    }
}
