//! `bureau self-update [--check]` (selfupdate.py `main`): asks the Companion update
//! (`bureau_core::companion_update`) what there is and whether this copy may install it, says so,
//! and only after a yes has it download, verify the publisher's signature and start the installer.
//! The decisions are the module's; this file puts them in words and asks the question.

use bureau_core::companion_update::{self, CompanionUpdate, Facts, Installer, Verdict};
use bureau_core::releases;
use bureau_core::text::printable;

use crate::console::Console;

pub struct Context<'a> {
    pub update: CompanionUpdate<'a>,
    pub installer: Installer<'a>,
    /// This computer's facts for the verdict (`Facts::of(&installer)`; tests pass their own).
    pub facts: Facts,
}

/// Returns the exit code.
pub async fn run(cx: &Context<'_>, check_only: bool, con: &mut dyn Console) -> i32 {
    let current = cx.update.current;
    let offer = match cx.update.check().await {
        Ok(o) => o,
        Err(e) => {
            con.say(&format!("update check failed: {e}"));
            return 1;
        }
    };
    let Some(offer) = offer else {
        con.say(&format!(
            "Bureau {current} is up to date (or no release is published yet)."
        ));
        return 0;
    };
    // What GitHub sent is printed only as a plain, GitHub-hosted address without control
    // characters; anything else is left out.
    let page = if releases::allowed_start(&offer.page) {
        format!(": {}", printable(&offer.page, 200))
    } else {
        String::new()
    };
    con.say(&format!(
        "Bureau {} is available (you have {}){page}",
        printable(&offer.version, 40),
        printable(current, 40),
    ));
    if check_only {
        return 0;
    }
    let verdict = companion_update::verdict(cx.facts);
    if let Some(reason) = verdict.reason() {
        con.say(reason);
        return i32::from(verdict.is_failure());
    }
    debug_assert_eq!(verdict, Verdict::Offer);
    let yes = con.ask("Download and install it now? [y/N] ");
    if !matches!(yes.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        return 0;
    }
    match cx.update.install(&offer, &cx.installer).await {
        Ok(started) => {
            con.say("the installer is running; Bureau restarts when it is done");
            // Keep the installer's file held until its process has ended.
            match started.wait() {
                Ok(Some(status)) if !status.success() => {
                    con.say(&format!("the installer ended with {status}"));
                    1
                }
                _ => 0,
            }
        }
        Err(e) => {
            con.say(&format!("update failed: {e}"));
            1
        }
    }
}

/// Which decisions are whose is tested in `companion_update` (the check, the skipped version, the
/// ladder) and `selfupdate` (what is trusted); these tests cover the words and the question.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;
    use bureau_core::ota::sha256_hex;
    use bureau_core::release_signing::{generate_key, sign_release};
    use bureau_core::selfupdate::{
        MANIFEST_NAME, MARKER_FILE, NO_PUBLISHER, SIGNATURE_NAME, UPDATE_HINT,
    };
    use bureau_core::web::{Web, WebError, WebGet};
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::Duration;

    struct Github(HashMap<String, Vec<u8>>);

    impl Github {
        fn web(&self) -> Web {
            std::sync::Arc::new(Github(self.0.clone()))
        }
    }

    impl WebGet for Github {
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

    const LIST: &str = "https://api.github.com/repos/o/r/releases?per_page=30";

    fn dl(name: &str) -> String {
        format!("https://github.com/o/r/releases/download/v0.4.0/{name}")
    }

    /// The newest release is v0.4.0, signed with `private`, its page `page`.
    fn world(private: &[u8], page: &str) -> Github {
        let (name, installer) = ("Bureau-Setup-0.4.0.exe", b"installer");
        let (manifest, sig) = sign_release(private, "v0.4.0", name, installer).unwrap();
        let sig = sig.into_bytes();
        let asset = |n: &str, body: &[u8]| serde_json::json!({"name": n, "size": body.len(), "browser_download_url": dl(n), "digest": format!("sha256:{}", sha256_hex(body))});
        let rel = serde_json::json!([{"tag_name": "v0.4.0", "html_url": page,
            "assets": [asset(name, installer), asset(MANIFEST_NAME, &manifest), asset(SIGNATURE_NAME, &sig)]}]);
        let mut m = HashMap::new();
        m.insert(LIST.to_string(), serde_json::to_vec(&rel).unwrap());
        m.insert(dl(name), installer.to_vec());
        m.insert(dl(MANIFEST_NAME), manifest);
        m.insert(dl(SIGNATURE_NAME), sig);
        Github(m)
    }

    const PAGE: &str = "https://github.com/o/r/releases/tag/v0.4.0";
    const MAY: Facts = Facts {
        installed: true,
        publisher_key: true,
        elevated: false,
    };

    /// Runs `bureau self-update` against `g` with this computer's `facts`.
    async fn self_update(
        g: &Github,
        current: &str,
        facts: Facts,
        check_only: bool,
        con: &mut Script,
        launch: bureau_core::selfupdate::Launch<'_>,
    ) -> i32 {
        let (app, tmp, dir) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        std::fs::write(app.path().join(MARKER_FILE), "").unwrap();
        let exe = app.path().join("Bureau.exe");
        let (_, public) = keys();
        let web = g.web();
        let cx = Context {
            update: CompanionUpdate {
                get: &web,
                repo: "o/r",
                token: "",
                dir: dir.path(),
                current,
            },
            installer: Installer {
                exe: &exe,
                tmp: tmp.path(),
                key: Some(&public),
                launch,
                elevated: facts.elevated,
            },
            facts,
        };
        run(&cx, check_only, con).await
    }

    /// One publisher key for the whole run (the worlds are signed with it).
    fn keys() -> (Vec<u8>, [u8; 32]) {
        static KEYS: std::sync::OnceLock<(Vec<u8>, [u8; 32])> = std::sync::OnceLock::new();
        KEYS.get_or_init(|| generate_key().unwrap()).clone()
    }

    fn nothing_to_run(_: &Path, _: &[String]) -> std::io::Result<Option<std::process::Child>> {
        panic!("nothing to run")
    }

    #[tokio::test]
    async fn up_to_date_says_so() {
        let mut con = Script::default();
        let g = world(&keys().0, PAGE);
        assert_eq!(
            self_update(&g, "0.4.0", MAY, false, &mut con, &nothing_to_run).await,
            0
        );
        assert_eq!(
            con.said,
            ["Bureau 0.4.0 is up to date (or no release is published yet)."]
        );
    }

    #[tokio::test]
    async fn check_only_names_the_release_and_stops() {
        let mut con = Script::default();
        let g = world(&keys().0, PAGE);
        assert_eq!(
            self_update(&g, "0.3.0", MAY, true, &mut con, &nothing_to_run).await,
            0
        );
        assert_eq!(
            con.said,
            [
                "Bureau 0.4.0 is available (you have 0.3.0): https://github.com/o/r/releases/tag/v0.4.0"
            ]
        );
        assert!(con.asked.is_empty());
    }

    #[tokio::test]
    async fn the_release_page_is_printed_only_if_it_is_githubs_and_without_control_characters() {
        for (page, want) in [
            (
                "https://github.com/o/r/releases/tag/v0.4.0\x1b[31m\nFORGED",
                "Bureau 0.4.0 is available (you have 0.3.0): https://github.com/o/r/releases/tag/v0.4.0[31mFORGED",
            ),
            (
                "https://evil.example/\x1b]0;owned\x07",
                "Bureau 0.4.0 is available (you have 0.3.0)",
            ),
            (
                "javascript:alert(1)",
                "Bureau 0.4.0 is available (you have 0.3.0)",
            ),
            ("", "Bureau 0.4.0 is available (you have 0.3.0)"),
        ] {
            let mut con = Script::default();
            let g = world(&keys().0, page);
            assert_eq!(
                self_update(&g, "0.3.0", MAY, true, &mut con, &nothing_to_run).await,
                0
            );
            assert_eq!(con.said, [want], "{page:?}");
        }
    }

    #[tokio::test]
    async fn only_a_yes_installs_and_the_installer_gets_the_agreed_arguments() {
        for (answer, runs) in [("y", 1), ("YES", 1), ("", 0), ("n", 0), ("maybe", 0)] {
            let mut con = Script::typing(&[answer]);
            let launched = Mutex::new(Vec::<Vec<String>>::new());
            let launch = |_: &Path, a: &[String]| {
                launched.lock().unwrap().push(a.to_vec());
                Ok(None)
            };
            let g = world(&keys().0, PAGE);
            assert_eq!(
                self_update(&g, "0.3.0", MAY, false, &mut con, &launch).await,
                0,
                "{answer:?}"
            );
            assert_eq!(launched.lock().unwrap().len(), runs, "{answer:?}");
            if runs == 1 {
                let args = launched.lock().unwrap()[0].clone();
                assert_eq!(args[..2], ["/S", "/UPDATE=1"]);
                // The update goes into the folder this program runs from.
                assert_eq!(args.len(), 3);
                assert!(args[2].starts_with("/DIR="), "{args:?}");
                assert!(
                    con.output()
                        .ends_with("the installer is running; Bureau restarts when it is done")
                );
            }
        }
    }

    #[tokio::test]
    async fn a_verdict_that_is_not_an_offer_is_said_and_nothing_is_asked() {
        for (facts, want, code) in [
            (
                Facts {
                    installed: false,
                    ..MAY
                },
                UPDATE_HINT,
                0,
            ),
            (
                Facts {
                    publisher_key: false,
                    ..MAY
                },
                NO_PUBLISHER,
                0,
            ),
            (
                Facts {
                    elevated: true,
                    ..MAY
                },
                bureau_core::private::ELEVATED_REFUSAL,
                1,
            ),
        ] {
            let mut con = Script::typing(&["y"]);
            let g = world(&keys().0, PAGE);
            assert_eq!(
                self_update(&g, "0.3.0", facts, false, &mut con, &nothing_to_run).await,
                code,
                "{facts:?}"
            );
            assert!(con.output().ends_with(want), "{}", con.output());
            assert!(con.asked.is_empty(), "{facts:?}");
        }
    }

    #[tokio::test]
    async fn a_failed_install_is_reported_with_exit_1() {
        // Signed by somebody else: the yes is given, the install refuses, nothing runs.
        let (thief, _) = generate_key().unwrap();
        let mut con = Script::typing(&["y"]);
        let g = world(&thief, PAGE);
        assert_eq!(
            self_update(&g, "0.3.0", MAY, false, &mut con, &nothing_to_run).await,
            1
        );
        assert!(
            con.output()
                .contains("update failed: the release is not signed by Bureau's publisher key"),
            "{}",
            con.output()
        );
    }

    #[tokio::test]
    async fn a_failed_check_is_reported_with_exit_1() {
        let mut con = Script::default();
        // An answer that isn't a release list: the check failed, it isn't "up to date".
        let mut broken = HashMap::new();
        broken.insert(LIST.to_string(), b"<html>".to_vec());
        assert_eq!(
            self_update(
                &Github(broken),
                "0.3.0",
                MAY,
                true,
                &mut con,
                &nothing_to_run
            )
            .await,
            1
        );
        assert!(
            con.output() == "update check failed: GitHub's answer wasn't JSON",
            "{}",
            con.output()
        );
    }
}
