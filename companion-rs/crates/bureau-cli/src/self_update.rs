//! `bureau self-update [--check]` (selfupdate.py `main`): ask GitHub, tell the person, and only
//! after a yes download, verify the publisher's signature, and start the installer.

use std::path::Path;

use bureau_core::releases;
use bureau_core::selfupdate::{self, Launch, NO_PUBLISHER, UPDATE_HINT};
use bureau_core::text::printable;
use bureau_core::web::Web;

use crate::console::Console;

pub struct Context<'a> {
    pub dir: &'a Path,
    pub repo: &'a str,
    pub token: &'a str,
    /// This program's version.
    pub current: &'a str,
    /// The running program (is the installer's marker beside it?).
    pub exe: &'a Path,
    /// Where the installer is staged.
    pub tmp: &'a Path,
    /// The publisher's key compiled into this build, if any.
    pub key: Option<&'a [u8; 32]>,
}

/// Returns the exit code.
pub async fn run(
    cx: &Context<'_>,
    check_only: bool,
    get: &Web,
    launch: Launch<'_>,
    con: &mut dyn Console,
) -> i32 {
    let skipped = selfupdate::load_state(cx.dir)
        .get("skipped")
        .and_then(|v| v.as_str().map(str::to_string));
    let offer =
        match selfupdate::check(get, cx.repo, cx.token, cx.current, skipped.as_deref()).await {
            Ok(o) => o,
            Err(e) => {
                con.say(&format!("update check failed: {e}"));
                return 1;
            }
        };
    let Some(offer) = offer else {
        con.say(&format!(
            "Bureau {} is up to date (or no release is published yet).",
            cx.current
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
        printable(cx.current, 40),
    ));
    if check_only {
        return 0;
    }
    if !selfupdate::is_installed_build(cx.exe) {
        con.say(UPDATE_HINT);
        return 0;
    }
    if cx.key.is_none() {
        con.say(NO_PUBLISHER);
        return 0;
    }
    if bureau_core::private::is_elevated() {
        con.say(bureau_core::private::ELEVATED_REFUSAL);
        return 1;
    }
    let yes = con.ask("Download and install it now? [y/N] ");
    if !matches!(yes.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        return 0;
    }
    match selfupdate::install(
        get, cx.repo, cx.token, cx.key, &offer, cx.current, cx.exe, cx.tmp, launch,
    )
    .await
    {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;
    use bureau_core::ota::sha256_hex;
    use bureau_core::selfupdate::{
        MANIFEST_NAME, MARKER_FILE, SIGNATURE_NAME, generate_key, sign_release,
    };
    use bureau_core::web::{WebError, WebGet};
    use std::collections::HashMap;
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

    const REPO: &str = "o/r";

    fn dl(name: &str) -> String {
        format!("https://github.com/o/r/releases/download/v0.4.0/{name}")
    }

    /// The newest release is v0.4.0, signed with `private`.
    fn world(private: &[u8], installer: &[u8]) -> Github {
        let name = "Bureau-Setup-0.4.0.exe";
        let (manifest, sig) = sign_release(private, "v0.4.0", name, installer).unwrap();
        let sig = sig.into_bytes();
        let asset = |n: &str, body: &[u8]| serde_json::json!({"name": n, "size": body.len(), "browser_download_url": dl(n), "digest": format!("sha256:{}", sha256_hex(body))});
        let rel = serde_json::json!([{"tag_name": "v0.4.0", "html_url": "https://github.com/o/r/releases/tag/v0.4.0",
            "assets": [asset(name, installer), asset(MANIFEST_NAME, &manifest), asset(SIGNATURE_NAME, &sig)]}]);
        let mut m = HashMap::new();
        m.insert(
            "https://api.github.com/repos/o/r/releases?per_page=30".to_string(),
            serde_json::to_vec(&rel).unwrap(),
        );
        m.insert(dl(name), installer.to_vec());
        m.insert(dl(MANIFEST_NAME), manifest);
        m.insert(dl(SIGNATURE_NAME), sig);
        Github(m)
    }

    struct Env {
        app: tempfile::TempDir,
        tmp: tempfile::TempDir,
        dir: tempfile::TempDir,
        exe: std::path::PathBuf,
    }

    fn env(installed: bool) -> Env {
        let app = tempfile::tempdir().unwrap();
        let exe = app.path().join("Bureau.exe");
        let e = Env {
            app,
            tmp: tempfile::tempdir().unwrap(),
            dir: tempfile::tempdir().unwrap(),
            exe,
        };
        if installed {
            std::fs::write(e.app.path().join(MARKER_FILE), "").unwrap();
        }
        e
    }

    fn cx<'a>(e: &'a Env, key: Option<&'a [u8; 32]>) -> Context<'a> {
        Context {
            dir: e.dir.path(),
            repo: REPO,
            token: "",
            current: "0.3.0",
            exe: &e.exe,
            tmp: e.tmp.path(),
            key,
        }
    }

    #[tokio::test]
    async fn up_to_date_says_so() {
        let (private, public) = generate_key().unwrap();
        let e = env(true);
        let mut con = Script::default();
        let mut c = cx(&e, Some(&public));
        c.current = "0.4.0";
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
        assert_eq!(
            run(
                &c,
                false,
                &world(&private, b"installer").web(),
                &launch,
                &mut con
            )
            .await,
            0
        );
        assert_eq!(
            con.said,
            ["Bureau 0.4.0 is up to date (or no release is published yet)."]
        );
    }

    #[tokio::test]
    async fn check_only_names_the_release_and_stops() {
        let (private, public) = generate_key().unwrap();
        let e = env(true);
        let mut con = Script::default();
        let c = cx(&e, Some(&public));
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
        assert_eq!(
            run(
                &c,
                true,
                &world(&private, b"installer").web(),
                &launch,
                &mut con
            )
            .await,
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

    /// The same world, with the release's web page address replaced.
    fn with_page(mut g: Github, page: &str) -> Github {
        let list = "https://api.github.com/repos/o/r/releases?per_page=30".to_string();
        let mut v: serde_json::Value = serde_json::from_slice(&g.0[&list]).unwrap();
        v[0]["html_url"] = page.into();
        g.0.insert(list, serde_json::to_vec(&v).unwrap());
        g
    }

    #[tokio::test]
    async fn the_release_page_is_printed_only_if_it_is_githubs_and_without_control_characters() {
        let (private, public) = generate_key().unwrap();
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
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
            let e = env(true);
            let mut con = Script::default();
            let c = cx(&e, Some(&public));
            let g = with_page(world(&private, b"installer"), page);
            assert_eq!(run(&c, true, &g.web(), &launch, &mut con).await, 0);
            assert_eq!(con.said, [want], "{page:?}");
        }
    }

    #[tokio::test]
    async fn only_a_yes_installs_and_the_installer_gets_the_agreed_arguments() {
        let (private, public) = generate_key().unwrap();
        for (answer, runs) in [("y", 1), ("YES", 1), ("", 0), ("n", 0), ("maybe", 0)] {
            let e = env(true);
            let mut con = Script::typing(&[answer]);
            let c = cx(&e, Some(&public));
            let launched = Mutex::new(Vec::<Vec<String>>::new());
            let launch = |_: &Path, a: &[String]| {
                launched.lock().unwrap().push(a.to_vec());
                Ok(None)
            };
            assert_eq!(
                run(
                    &c,
                    false,
                    &world(&private, b"installer").web(),
                    &launch,
                    &mut con
                )
                .await,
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
    async fn a_copy_that_is_not_installed_is_told_how_to_update_and_not_asked() {
        let (private, public) = generate_key().unwrap();
        let e = env(false);
        let mut con = Script::typing(&["y"]);
        let c = cx(&e, Some(&public));
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
        assert_eq!(
            run(
                &c,
                false,
                &world(&private, b"installer").web(),
                &launch,
                &mut con
            )
            .await,
            0
        );
        assert!(con.output().ends_with(UPDATE_HINT), "{}", con.output());
        assert!(con.asked.is_empty());
    }

    #[tokio::test]
    async fn a_build_without_a_publisher_key_says_so_and_does_not_ask() {
        let (private, _) = generate_key().unwrap();
        let e = env(true);
        let mut con = Script::typing(&["y"]);
        let c = cx(&e, None);
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
        assert_eq!(
            run(
                &c,
                false,
                &world(&private, b"installer").web(),
                &launch,
                &mut con
            )
            .await,
            0
        );
        assert!(con.output().ends_with(NO_PUBLISHER), "{}", con.output());
        assert!(con.asked.is_empty());
    }

    #[tokio::test]
    async fn a_release_signed_by_somebody_else_fails_after_the_yes_and_runs_nothing() {
        let (_, public) = generate_key().unwrap();
        let (thief, _) = generate_key().unwrap();
        let e = env(true);
        let mut con = Script::typing(&["y"]);
        let c = cx(&e, Some(&public));
        let launch = |_: &Path, _: &[String]| panic!("must not run");
        assert_eq!(
            run(&c, false, &world(&thief, b"evil").web(), &launch, &mut con).await,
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
        let (_, public) = generate_key().unwrap();
        let e = env(true);
        let mut con = Script::default();
        let mut c = cx(&e, Some(&public));
        c.repo = "not a repo";
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
        assert_eq!(
            run(&c, true, &Github(HashMap::new()).web(), &launch, &mut con).await,
            1
        );
        assert!(
            con.output()
                .starts_with("update check failed: [updates] repo must be owner/name"),
            "{}",
            con.output()
        );
    }

    #[tokio::test]
    async fn a_skipped_version_is_not_offered() {
        let (private, public) = generate_key().unwrap();
        let e = env(true);
        selfupdate::skip_version(e.dir.path(), "0.4.0").unwrap();
        let mut con = Script::default();
        let c = cx(&e, Some(&public));
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
        assert_eq!(
            run(
                &c,
                false,
                &world(&private, b"installer").web(),
                &launch,
                &mut con
            )
            .await,
            0
        );
        assert!(con.output().contains("is up to date"), "{}", con.output());
    }
}
