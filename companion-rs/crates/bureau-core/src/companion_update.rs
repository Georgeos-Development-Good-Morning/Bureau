//! The companion's own update, as `bureau self-update` and the tray app both see it (GLOSSARY.md
//! "Companion update"): the version a person skipped, the check (the newest Release carrying the
//! companion's installer, if it is newer than this program and not skipped), and whether this
//! copy may install it here (`verdict`). The programs only put its answers in words.
//!
//! What is trusted, and how an installer is verified and started, stays in `selfupdate.rs`;
//! `install` here is that one path, unchanged, and still refuses what `verdict` refuses.

use std::path::Path;

use serde_json::Value;

use crate::atomic;
use crate::releases::{self, Release, ReleaseError};
use crate::selfupdate::{self, Launch, NO_PUBLISHER, Started, UPDATE_HINT, UpdateError};
use crate::web::Web;

// ---- the skipped version ---------------------------------------------------------------

/// Where the skipped version is kept, in the config folder: `{"skipped": "<version>"}`. The name
/// and format are fixed (existing users' files must keep working); other keys are kept.
const STATE_FILE: &str = "update-state.json";
/// The file holds a version; one bigger than this is not ours.
const STATE_LIMIT: u64 = 16 * 1024;

/// The state file as a JSON object; empty when it is missing, too big, not JSON or not an object.
fn state(dir: &Path) -> Value {
    crate::text::read_capped(&dir.join(STATE_FILE), STATE_LIMIT)
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Default::default()))
}

/// The version a person chose to skip.
pub fn skipped(dir: &Path) -> Option<String> {
    state(dir)
        .get("skipped")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Remembers `version` as skipped: it is not offered again. The file's other keys are kept and
/// it is replaced atomically.
pub fn skip(dir: &Path, version: &str) -> std::io::Result<()> {
    let mut state = state(dir);
    state["skipped"] = Value::from(version);
    atomic::write(&dir.join(STATE_FILE), state.to_string().as_bytes())
}

// ---- the check -------------------------------------------------------------------------

/// Where the companion's releases come from, and who is asking.
pub struct CompanionUpdate<'a> {
    /// The door to GitHub (`GithubHttp`; a fake in tests).
    pub get: &'a Web,
    /// `[updates] repo`.
    pub repo: &'a str,
    /// The GitHub token, empty when none is saved.
    pub token: &'a str,
    /// The config folder, where the skipped version is kept.
    pub dir: &'a Path,
    /// This program's version.
    pub current: &'a str,
}

impl CompanionUpdate<'_> {
    /// The release to offer: the newest one carrying the installer, when it is strictly newer than
    /// this program and not the skipped version. Downloads nothing; None when there is nothing to
    /// offer (also when no release exists, or this program's version can't be read).
    pub async fn check(&self) -> Result<Option<Release>, UpdateError> {
        let skipped = skipped(self.dir);
        let offer = match releases::latest(
            self.get,
            self.repo,
            self.token,
            &selfupdate::is_installer,
            "installer",
        )
        .await
        {
            Ok(o) => o,
            Err(ReleaseError::NoRelease(_)) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if !releases::is_newer(Some(&offer.version), Some(self.current))
            || skipped.as_deref() == Some(offer.version.as_str())
        {
            return Ok(None);
        }
        Ok(Some(offer))
    }

    /// Verifies, downloads and starts `offer`'s installer (`selfupdate::install`, every check of
    /// it kept). Only after the person said yes to a `Verdict::Offer`.
    pub async fn install(
        &self,
        offer: &Release,
        here: &Installer<'_>,
    ) -> Result<Started, UpdateError> {
        selfupdate::install(
            self.get,
            self.repo,
            self.token,
            here.key,
            offer,
            self.current,
            here.exe,
            here.tmp,
            here.launch,
            here.elevated,
        )
        .await
    }
}

/// What installing needs from this computer.
pub struct Installer<'a> {
    /// The running program (is the installer's marker beside it?).
    pub exe: &'a Path,
    /// Where the installer is staged (`private::updates_dir`, never the shared temp folder).
    pub tmp: &'a Path,
    /// The publisher's key compiled into this build, if any (`selfupdate::publisher_key`).
    pub key: Option<&'a [u8; 32]>,
    /// How the installer is started (`selfupdate::spawn`; tests pass their own).
    pub launch: Launch<'a>,
    /// This process runs with administrator rights (`private::is_elevated()`; tests pass their
    /// own, since CI runners are elevated). `install` refuses when it is.
    pub elevated: bool,
}

// ---- may this copy install it? ---------------------------------------------------------

/// The facts about this computer the verdict needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    /// The installer's marker is beside the running program (`selfupdate::is_installed_build`).
    pub installed: bool,
    /// A publisher key was compiled in.
    pub publisher_key: bool,
    /// This process runs with administrator rights (`private::is_elevated`).
    pub elevated: bool,
}

impl Facts {
    /// The facts of this process, read from the OS.
    pub fn of(installer: &Installer<'_>) -> Self {
        Self {
            installed: selfupdate::is_installed_build(installer.exe),
            publisher_key: installer.key.is_some(),
            elevated: installer.elevated,
        }
    }
}

/// What may be done with an offered release on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Ask the person; install after a yes.
    Offer,
    /// Can't install here: this copy wasn't put there by the installer, so it updates the way it
    /// was installed.
    NotInstalled,
    /// Needs a key: no publisher key was compiled in, so nobody can check who published it.
    NoPublisherKey,
    /// Can't install here: running elevated, the installer would be too.
    Elevated,
}

impl Verdict {
    /// Why it can't be offered, in the words the programs show. None for `Offer`.
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Verdict::Offer => None,
            Verdict::NotInstalled => Some(UPDATE_HINT),
            Verdict::NoPublisherKey => Some(NO_PUBLISHER),
            Verdict::Elevated => Some(crate::private::ELEVATED_REFUSAL),
        }
    }

    /// A refusal the person must act on (run Bureau again as their normal user), not advice.
    pub fn is_failure(self) -> bool {
        self == Verdict::Elevated
    }
}

/// The ladder, in this order: installed by the installer, then a publisher key, then not elevated.
pub fn verdict(facts: Facts) -> Verdict {
    if !facts.installed {
        Verdict::NotInstalled
    } else if !facts.publisher_key {
        Verdict::NoPublisherKey
    } else if facts.elevated {
        Verdict::Elevated
    } else {
        Verdict::Offer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release_signing::{generate_key, sign_release};
    use crate::selfupdate::{MANIFEST_NAME, MARKER_FILE, SIGNATURE_NAME};
    use crate::testing::FakeReleases;
    use std::path::PathBuf;
    use std::sync::Mutex;

    /// The newest release is `tag`, its installer signed with `private`.
    fn world(private: &[u8], tag: &str, installer: &[u8]) -> FakeReleases {
        let name = format!("Bureau-Setup-{}.exe", tag.trim_start_matches('v'));
        let (manifest, sig) = sign_release(private, tag, &name, installer).unwrap();
        FakeReleases::default().publish(
            tag,
            &[
                (&name, installer),
                (MANIFEST_NAME, &manifest),
                (SIGNATURE_NAME, sig.as_bytes()),
            ],
        )
    }

    fn update<'a>(get: &'a Web, dir: &'a Path, current: &'a str) -> CompanionUpdate<'a> {
        CompanionUpdate {
            get,
            repo: "o/r",
            token: "",
            dir,
            current,
        }
    }

    async fn offered(g: &FakeReleases, dir: &Path, current: &str) -> Option<String> {
        let web = g.web();
        update(&web, dir, current)
            .check()
            .await
            .unwrap()
            .map(|r| r.version)
    }

    #[tokio::test]
    async fn only_a_newer_release_that_was_not_skipped_is_offered() {
        let (private, _) = generate_key().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let g = world(&private, "v0.4.0", b"installer");
        assert_eq!(
            offered(&g, dir.path(), "0.3.0").await.as_deref(),
            Some("0.4.0")
        );
        assert_eq!(offered(&g, dir.path(), "0.4.0").await, None, "same version");
        assert_eq!(
            offered(&g, dir.path(), "0.5.0").await,
            None,
            "never a downgrade"
        );
        assert_eq!(
            offered(&g, dir.path(), "junk").await,
            None,
            "unreadable current: no guess"
        );
        assert_eq!(
            offered(&FakeReleases::default(), dir.path(), "0.3.0").await,
            None,
            "no releases"
        );
        skip(dir.path(), "0.4.0").unwrap();
        assert_eq!(skipped(dir.path()).as_deref(), Some("0.4.0"));
        assert_eq!(offered(&g, dir.path(), "0.3.0").await, None, "skipped");
        // A newer release than the skipped one is offered again.
        let g = world(&private, "v0.4.1", b"installer");
        assert_eq!(
            offered(&g, dir.path(), "0.3.0").await.as_deref(),
            Some("0.4.1")
        );
    }

    #[tokio::test]
    async fn a_failed_check_is_an_error_not_nothing_to_offer() {
        let dir = tempfile::tempdir().unwrap();
        let web = FakeReleases::default().web();
        let mut u = update(&web, dir.path(), "0.3.0");
        u.repo = "not a repo";
        let e = u.check().await.unwrap_err();
        assert!(
            e.to_string()
                .starts_with("[updates] repo must be owner/name"),
            "{e}"
        );
    }

    #[test]
    fn the_skipped_version_is_read_from_the_file_existing_users_have() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(skipped(dir.path()), None);
        // Written by an earlier companion, with keys this one doesn't know.
        std::fs::write(
            dir.path().join("update-state.json"),
            r#"{"skipped": "0.4.0", "seen": 3}"#,
        )
        .unwrap();
        assert_eq!(skipped(dir.path()).as_deref(), Some("0.4.0"));
        skip(dir.path(), "0.5.0").unwrap();
        let on_disk = || std::fs::read_to_string(dir.path().join("update-state.json")).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&on_disk()).unwrap(),
            serde_json::json!({"skipped": "0.5.0", "seen": 3})
        );
        let big = format!(
            "{{\"skipped\":\"0.4.0\",\"pad\":\"{}\"}}",
            "x".repeat(16 * 1024)
        );
        for not_ours in [r#"{"skipped": 4}"#, "[1,2]", "garbage", "", big.as_str()] {
            std::fs::write(dir.path().join("update-state.json"), not_ours).unwrap();
            assert_eq!(skipped(dir.path()), None, "{not_ours:.20}");
        }
        // A file that wasn't ours is replaced by one that is, in the same format.
        skip(dir.path(), "0.6.0").unwrap();
        assert_eq!(on_disk(), r#"{"skipped":"0.6.0"}"#);
    }

    #[test]
    fn the_ladder_installed_then_key_then_not_elevated() {
        let f = |installed, publisher_key, elevated| {
            verdict(Facts {
                installed,
                publisher_key,
                elevated,
            })
        };
        assert_eq!(f(true, true, false), Verdict::Offer);
        // Each rung, and the first failing rung wins.
        assert_eq!(f(false, true, false), Verdict::NotInstalled);
        assert_eq!(f(false, false, true), Verdict::NotInstalled);
        assert_eq!(f(true, false, false), Verdict::NoPublisherKey);
        assert_eq!(f(true, false, true), Verdict::NoPublisherKey);
        assert_eq!(f(true, true, true), Verdict::Elevated);
        // The words, and which refusal is a failure.
        assert_eq!(Verdict::Offer.reason(), None);
        assert_eq!(Verdict::NotInstalled.reason(), Some(UPDATE_HINT));
        assert_eq!(Verdict::NoPublisherKey.reason(), Some(NO_PUBLISHER));
        assert_eq!(
            Verdict::Elevated.reason(),
            Some(crate::private::ELEVATED_REFUSAL)
        );
        assert!(Verdict::Elevated.is_failure());
        for v in [
            Verdict::Offer,
            Verdict::NotInstalled,
            Verdict::NoPublisherKey,
        ] {
            assert!(!v.is_failure(), "{v:?}");
        }
    }

    #[test]
    fn the_facts_are_read_from_the_program_and_the_build() {
        let app = tempfile::tempdir().unwrap();
        let exe = app.path().join("Bureau.exe");
        let launch = |_: &Path, _: &[String]| Ok(None);
        let key = [7u8; 32];
        let mut here = Installer {
            exe: &exe,
            tmp: app.path(),
            key: None,
            launch: &launch,
            elevated: false,
        };
        let facts = Facts::of(&here);
        assert!(!facts.installed && !facts.publisher_key);
        assert_eq!(facts.elevated, here.elevated);
        std::fs::write(app.path().join(MARKER_FILE), "").unwrap();
        here.key = Some(&key);
        let facts = Facts::of(&here);
        assert!(facts.installed && facts.publisher_key);
    }

    #[tokio::test]
    async fn install_is_selfupdate_s_with_every_check_kept() {
        let (private, public) = generate_key().unwrap();
        let (app, tmp, dir) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        std::fs::write(app.path().join(MARKER_FILE), "").unwrap();
        let exe = app.path().join("Bureau.exe");
        let launched = Mutex::new(Vec::<(PathBuf, Vec<String>)>::new());
        let launch = |p: &Path, a: &[String]| {
            launched.lock().unwrap().push((p.to_path_buf(), a.to_vec()));
            Ok(None)
        };
        let here = Installer {
            exe: &exe,
            tmp: tmp.path(),
            key: Some(&public),
            launch: &launch,
            elevated: false,
        };
        let g = world(&private, "v0.4.0", b"installer");
        let web = g.web();
        let u = update(&web, dir.path(), "0.3.0");
        let offer = u.check().await.unwrap().unwrap();
        let started = u.install(&offer, &here).await.unwrap();
        assert_eq!(started.path.file_name().unwrap(), "Bureau-Setup-0.4.0.exe");
        assert_eq!(launched.lock().unwrap()[0].1[..2], ["/S", "/UPDATE=1"]);
        drop(started);
        // Signed by somebody else: refused, nothing more started.
        let (thief, _) = generate_key().unwrap();
        let g = world(&thief, "v0.4.0", b"evil");
        let web = g.web();
        let u = update(&web, dir.path(), "0.3.0");
        let offer = u.check().await.unwrap().unwrap();
        let e = u.install(&offer, &here).await.unwrap_err();
        assert!(
            e.to_string()
                .contains("not signed by Bureau's publisher key"),
            "{e}"
        );
        // Without a key: refused before anything is downloaded.
        let no_key = Installer { key: None, ..here };
        let before = g.asked().len();
        let e = u.install(&offer, &no_key).await.unwrap_err();
        assert!(e.to_string().contains("BUREAU_RELEASE_PUBKEY"), "{e}");
        assert_eq!(g.asked().len(), before);
        assert_eq!(launched.lock().unwrap().len(), 1);
    }
}
