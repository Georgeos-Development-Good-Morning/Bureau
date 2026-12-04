//! `bureau update <bureau.bin>` (ota.py `send_update`) and `bureau check-update` (updates.py
//! `check_update_main`).
//!
//! `update` sends the image the person chose, and only after the board's own "Allow?" has been
//! tapped. It never decides anything for the board: the board's bootloader rolls back to the
//! old firmware by itself if the new one can't get onto Wi-Fi within 30 s. What is added over
//! the Python command is the end of the story: after the board restarts, ask it which firmware
//! it runs, so "installed" and "rolled back" don't look the same.
//!
//! These commands flash a real board. They are never run by a test against real hardware: tests
//! use a fake board in this process (bureau-core's `testing::dual_board`) or the Python mock
//! board, and a person runs them against hardware only when they have said so.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use bureau_core::board_info;
use bureau_core::boardhttp::BoardHttp;
use bureau_core::config::Config;
use bureau_core::credentials::Credentials;
use bureau_core::ota::{
    self, AskParams, Asked, ImageProblem, Upload, ask_board, board_firmware, check_image,
    image_version, is_signed, post_image, sha256_hex,
};
use bureau_core::releases::Get;
use bureau_core::text::{clip_utf8, printable};
use bureau_core::updates::{self, Settings};

use crate::console::Console;

pub struct UpdateParams<'a> {
    pub host: &'a str,
    pub port: u16,
    pub file: &'a Path,
    pub force: bool,
    /// Ask the board which firmware it runs once it has restarted.
    pub verify: bool,
    pub computer: &'a str,
    /// This companion's version, for the sign-in that verifies.
    pub version: &'a str,
    pub poll: Duration,
    pub verify_within: Duration,
    pub verify_every: Duration,
}

impl UpdateParams<'_> {
    pub const POLL: Duration = ota::POLL;
    /// The board restarts, may roll back after 30 s, and restarts again: look for a minute and a half.
    pub const VERIFY_WITHIN: Duration = Duration::from_secs(90);
    pub const VERIFY_EVERY: Duration = Duration::from_secs(3);
}

fn percent(sent: usize, total: usize) -> usize {
    (sent * 100).checked_div(total).unwrap_or(100)
}

/// Waits for the board to say it runs `expected`. `Ok(true)`: it does (or it came back and
/// doesn't say, which is told); `Ok(false)`: it came back on something else.
async fn confirm(
    p: &UpdateParams<'_>,
    creds: &Credentials,
    expected: &str,
    con: &mut dyn Console,
) -> bool {
    con.say("waiting for the board to restart...");
    let deadline = tokio::time::Instant::now() + p.verify_within;
    let mut last: Option<String> = None;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match board_firmware(
            p.host,
            p.port,
            creds,
            p.version,
            p.computer,
            left,
            p.verify_every,
        )
        .await
        {
            Ok(Some(fw)) if fw == expected => {
                con.say(&format!("the board is back on firmware {fw}."));
                return true;
            }
            Ok(Some(fw)) => last = Some(fw),
            Ok(None) => {
                con.say("the board is back (it didn't say which firmware it runs).");
                return true;
            }
            // The deadline cuts the attempt in flight; where it lands is luck. Once the
            // board has been seen running something, that sighting decides the outcome.
            Err(_) if last.is_some() => break,
            Err(e) => {
                con.say(&format!(
                    "couldn't confirm the new firmware: {}. Check the board's screen.",
                    printable(&e, 120)
                ));
                return true;
            }
        }
        if tokio::time::Instant::now() + p.verify_every >= deadline {
            break;
        }
        tokio::time::sleep(p.verify_every).await;
    }
    let seen = last.unwrap_or_default();
    con.say(&format!(
        "the board runs {seen}, not {expected}: the new firmware did not stay. If it couldn't get onto Wi-Fi the board \
goes back to the old one by itself; check its screen."
    ));
    false
}

enum ReadProblem {
    Io(std::io::Error),
    Image(ImageProblem),
}

/// Reads at most `limit` + 1 bytes, so an endless or huge file never fills memory.
fn read_bounded(r: impl std::io::Read, limit: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    r.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The image file, refused by its size before any of it is read, and read through a bound
/// in case it grows meanwhile.
fn read_image(path: &Path) -> Result<Vec<u8>, ReadProblem> {
    let file = std::fs::File::open(path).map_err(ReadProblem::Io)?;
    let len = file.metadata().map_err(ReadProblem::Io)?.len();
    if len > ota::SLOT_BYTES as u64 {
        return Err(ReadProblem::Image(ImageProblem::TooBig(
            usize::try_from(len).unwrap_or(usize::MAX),
        )));
    }
    read_bounded(file, ota::SLOT_BYTES).map_err(ReadProblem::Io)
}

/// `bureau update`: returns the exit code.
pub async fn update(
    p: &UpdateParams<'_>,
    creds: &Credentials,
    con: &mut dyn Console,
    cancel: &AtomicBool,
) -> i32 {
    let image = match read_image(p.file) {
        Ok(i) => i,
        Err(ReadProblem::Io(e)) => {
            con.say(&format!("can't read {}: {e}", p.file.display()));
            return 1;
        }
        Err(ReadProblem::Image(problem)) => {
            con.say(&format!("{}: {problem}", p.file.display()));
            return 1;
        }
    };
    if let Err(problem) = check_image(&image) {
        let name = p.file.display();
        con.say(&match problem {
            ImageProblem::Empty | ImageProblem::NotFirmware => {
                format!("{name} doesn't look like ESP32 firmware (expected bureau.bin from the firmware build)")
            }
            other => format!("{name}: {other}"),
        });
        return 1;
    }
    if !is_signed(&image) {
        con.say("note: this image is not signed. Boards running signed-update firmware refuse it (see docs/SECURITY.md); others accept it.");
    }
    let http = BoardHttp::new(p.host, p.port, creds.clone());
    let version = image_version(&image);
    let ask = AskParams {
        version: version.clone().unwrap_or_default(),
        computer: clip_utf8(p.computer, 31).to_string(),
        force: p.force,
        source: String::new(),
        sha256: Some(sha256_hex(&image)),
    };
    // Said from inside the callback: the person must read it while the board is waiting for
    // the tap, not after it is over.
    let asked = {
        let mut on_wait = || con.say("waiting for you to tap Allow on the board (60 s)...");
        ask_board(&http, creds, &ask, p.poll, &mut on_wait, cancel).await
    };
    let grant = match &asked {
        Asked::Allowed(g) => {
            con.say("allowed on the board.");
            g.clone()
        }
        Asked::Unsupported => {
            con.say("note: this board's firmware is from before updates asked for a tap; sending directly.");
            String::new()
        }
        Asked::Unreachable(m) => {
            con.say(&format!(
                "{m}. Nothing was sent or queued: check that it is on and on this network, then run the command again."
            ));
            return 1;
        }
        other => {
            con.say(&format!(
                "update not started: {}",
                other.problem().unwrap_or_default()
            ));
            return 1;
        }
    };
    con.say(&format!(
        "sending {:.0} KB to {}; the screen shows progress...",
        image.len() as f64 / 1024.0,
        http.host()
    ));
    let total = image.len();
    let mut shown = usize::MAX;
    let result = {
        let mut on_progress = |sent: usize| {
            let step = percent(sent, total) / 10 * 10;
            if step != shown {
                shown = step;
                con.progress(&format!("sending... {step}%"));
            }
        };
        post_image(
            &http,
            creds,
            &image,
            &grant,
            p.force,
            ota::UPLOAD_TIMEOUT,
            &mut on_progress,
            cancel,
        )
        .await
    };
    match result {
        Upload::Installed(text) => {
            con.say(&text);
            match (p.verify, version) {
                (true, Some(expected)) => {
                    if confirm(p, creds, &expected, con).await {
                        0
                    } else {
                        1
                    }
                }
                _ => 0,
            }
        }
        Upload::Rejected(m) | Upload::Failed(m) => {
            con.say(&m);
            1
        }
        Upload::Cancelled => {
            con.say("cancelled");
            1
        }
    }
}

/// `bureau check-update`: what GitHub has against what the board runs; installs nothing and
/// opens no connection to the board (the running companion's last report has its version).
pub async fn check_update(
    dir: &Path,
    cfg: &Config,
    get: &dyn Get,
    github_token: &str,
    board_version: Option<&str>,
    con: &mut dyn Console,
) -> i32 {
    let settings = Settings::from_config(cfg);
    let (version, source) = match board_version {
        Some(v) => (Some(v.to_string()), "given"),
        None => {
            let diag = board_info::read(&board_info::diag_path(dir));
            let fw = diag.and_then(|d| {
                d.get("firmware")
                    .and_then(|f| f.as_str().map(str::to_string))
            });
            (fw, "its last report to the companion")
        }
    };
    let out = updates::find(get, &settings.repo, github_token, version.as_deref(), dir).await;
    let (lines, code) = updates::report(
        &settings.repo,
        version.as_deref(),
        source,
        &out,
        settings.firmware,
    );
    for line in lines {
        con.say(&line);
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;
    use bureau_core::releases::{Fetched, GetError};
    use bureau_core::secrets::Token;
    use bureau_core::testing::{HttpRequest, dual_board, fixture_cert};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    const GRANT: &str = "0123456789abcdef";

    fn creds() -> Credentials {
        Credentials {
            token: Token::new("s3cret-token"),
            pin: fixture_cert("test"),
        }
    }

    /// A fake image the board's checks would accept: magic, app descriptor with the version.
    fn image(version: &str, len: usize) -> Vec<u8> {
        let mut im = vec![0u8; len];
        im[0] = 0xE9;
        im[32..36].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
        im[48..48 + version.len()].copy_from_slice(version.as_bytes());
        im
    }

    struct Fx {
        dir: tempfile::TempDir,
        file: std::path::PathBuf,
    }

    fn fx(bytes: &[u8]) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bureau.bin");
        std::fs::write(&file, bytes).unwrap();
        Fx { dir, file }
    }

    fn params<'a>(f: &'a Fx, port: u16, verify: bool) -> UpdateParams<'a> {
        UpdateParams {
            host: "127.0.0.1",
            port,
            file: &f.file,
            force: false,
            verify,
            computer: "LAPTOP",
            version: "0.3.0",
            poll: Duration::from_millis(10),
            verify_within: Duration::from_secs(5),
            verify_every: Duration::from_millis(50),
        }
    }

    type Log = Arc<Mutex<Vec<HttpRequest>>>;

    /// A board that asks, is allowed (after `polls` polls), takes the image, and then runs
    /// `after_install` as its firmware (an old version = it rolled back).
    async fn board(
        polls: usize,
        after_install: &'static str,
    ) -> (bureau_core::testing::TlsServer, Log) {
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let firmware = Arc::new(Mutex::new("0.3.17".to_string()));
        let (l, fw) = (log.clone(), firmware.clone());
        let n = Mutex::new(0usize);
        let server = dual_board(
            "test",
            move |r| {
                l.lock().unwrap().push(r.clone());
                match (r.method.as_str(), r.path.as_str()) {
                    ("POST", "/update/request") => (
                        200,
                        format!(r#"{{"id":"{GRANT}","state":"asking","wait_s":60}}"#),
                    ),
                    ("GET", "/update/status") => {
                        let mut n = n.lock().unwrap();
                        *n += 1;
                        let state = if *n > polls { "allowed" } else { "asking" };
                        (200, format!(r#"{{"state":"{state}"}}"#))
                    }
                    ("POST", "/update") => {
                        *fw.lock().unwrap() = after_install.to_string();
                        (200, "ok, restarting".to_string())
                    }
                    _ => (404, String::new()),
                }
            },
            firmware,
        )
        .await;
        (server, log)
    }

    fn paths(log: &Log) -> Vec<String> {
        log.lock()
            .unwrap()
            .iter()
            .map(|r| format!("{} {}", r.method, r.path))
            .collect()
    }

    #[tokio::test]
    async fn the_whole_conversation_ends_with_the_board_on_the_new_firmware() {
        let im = image("0.3.18", 300_000);
        let f = fx(&im);
        let (server, log) = board(2, "0.3.18").await;
        let mut con = Script::default();
        let code = update(
            &params(&f, server.port, true),
            &creds(),
            &mut con,
            &AtomicBool::new(false),
        )
        .await;
        let out = con.output();
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            paths(&log)
                .iter()
                .filter(|p| !p.contains("/ws"))
                .cloned()
                .collect::<Vec<_>>(),
            [
                "POST /update/request",
                "GET /update/status",
                "GET /update/status",
                "GET /update/status",
                "POST /update"
            ]
        );
        for want in [
            "note: this image is not signed",
            "waiting for you to tap Allow on the board (60 s)...",
            "allowed on the board.",
            "sending 293 KB to 127.0.0.1; the screen shows progress...",
            "ok, restarting",
            "waiting for the board to restart...",
            "the board is back on firmware 0.3.18.",
        ] {
            assert!(out.contains(want), "{want:?} not in\n{out}");
        }
        let upload = log
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.path == "/update")
            .cloned()
            .unwrap();
        assert_eq!(upload.body, im, "the image the person chose, whole");
        assert_eq!(upload.header("x-bureau-grant"), Some(GRANT));
        assert_eq!(upload.header("x-bureau-token"), Some("s3cret-token"));
        let first = log.lock().unwrap()[0].clone();
        assert_eq!(first.header("x-bureau-version"), Some("0.3.18"));
        assert_eq!(
            first.header("x-bureau-sha256"),
            Some(sha256_hex(&im).as_str())
        );
        assert_eq!(first.header("x-bureau-computer"), Some("LAPTOP"));
        assert!(
            con.progressed.first().is_some_and(|p| p == "sending... 0%")
                && con
                    .progressed
                    .last()
                    .is_some_and(|p| p == "sending... 100%"),
            "{:?}",
            con.progressed
        );
        assert!(
            con.progressed.windows(2).all(|w| w[0] != w[1]),
            "each step once"
        );
        assert!(!out.contains("s3cret-token"));
    }

    #[tokio::test]
    async fn a_board_that_rolls_back_is_not_called_a_success() {
        let f = fx(&image("0.3.18", 5000));
        let (server, _) = board(0, "0.3.17").await; // comes back on the old firmware
        let mut p = params(&f, server.port, true);
        // Long enough for one whole attempt on a loaded machine: an attempt now ends at the deadline.
        p.verify_within = Duration::from_millis(1500);
        let mut con = Script::default();
        assert_eq!(
            update(&p, &creds(), &mut con, &AtomicBool::new(false)).await,
            1
        );
        assert!(
            con.output().contains("the board runs 0.3.17, not 0.3.18"),
            "{}",
            con.output()
        );
    }

    #[tokio::test]
    async fn verification_can_be_turned_off() {
        let f = fx(&image("0.3.18", 5000));
        let (server, log) = board(0, "0.3.17").await;
        let mut con = Script::default();
        assert_eq!(
            update(
                &params(&f, server.port, false),
                &creds(),
                &mut con,
                &AtomicBool::new(false)
            )
            .await,
            0
        );
        assert!(!paths(&log).iter().any(|p| p.contains("/ws")));
        assert!(!con.output().contains("waiting for the board to restart"));
    }

    #[tokio::test]
    async fn the_boards_no_stops_the_update_before_a_byte_is_sent() {
        let f = fx(&image("0.3.18", 5000));
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        let server = dual_board(
            "test",
            move |r| {
                l.lock().unwrap().push(r.clone());
                match r.path.as_str() {
                    "/update/request" => (200, format!(r#"{{"id":"{GRANT}","state":"asking"}}"#)),
                    _ => (200, r#"{"state":"denied"}"#.to_string()),
                }
            },
            Arc::new(Mutex::new(String::new())),
        )
        .await;
        let mut con = Script::default();
        assert_eq!(
            update(
                &params(&f, server.port, true),
                &creds(),
                &mut con,
                &AtomicBool::new(false)
            )
            .await,
            1
        );
        assert!(
            con.output()
                .contains("update not started: refused on the board"),
            "{}",
            con.output()
        );
        assert!(!paths(&log).contains(&"POST /update".to_string()));
    }

    #[tokio::test]
    async fn an_older_board_that_does_not_ask_gets_the_image_directly() {
        let f = fx(&image("0.3.18", 5000));
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        let server = dual_board(
            "test",
            move |r| {
                l.lock().unwrap().push(r.clone());
                if r.path == "/update/request" {
                    (404, String::new())
                } else {
                    (200, "done".into())
                }
            },
            Arc::new(Mutex::new("0.3.18".to_string())),
        )
        .await;
        let mut con = Script::default();
        assert_eq!(
            update(
                &params(&f, server.port, true),
                &creds(),
                &mut con,
                &AtomicBool::new(false)
            )
            .await,
            0,
            "{}",
            con.output()
        );
        assert!(
            con.output()
                .contains("from before updates asked for a tap; sending directly."),
            "{}",
            con.output()
        );
        let up = log
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.path == "/update")
            .cloned()
            .unwrap();
        assert_eq!(up.header("x-bureau-grant"), None);
    }

    #[tokio::test]
    async fn the_boards_refusal_of_the_image_is_reported() {
        let f = fx(&image("0.3.18", 5000));
        let server = dual_board(
            "test",
            |r| match r.path.as_str() {
                "/update/request" => (200, format!(r#"{{"id":"{GRANT}","state":"allowed"}}"#)),
                _ => (403, "image is not signed with this board's key".to_string()),
            },
            Arc::new(Mutex::new(String::new())),
        )
        .await;
        let mut con = Script::default();
        assert_eq!(
            update(
                &params(&f, server.port, true),
                &creds(),
                &mut con,
                &AtomicBool::new(false)
            )
            .await,
            1
        );
        assert!(
            con.output()
                .contains("the board refused the update: 403 image is not signed"),
            "{}",
            con.output()
        );
    }

    #[tokio::test]
    async fn files_that_are_not_firmware_are_never_sent() {
        let (server, log) = board(0, "x").await;
        for (bytes, want) in [
            (
                b"MZ not firmware".to_vec(),
                "doesn't look like ESP32 firmware",
            ),
            (Vec::new(), "doesn't look like ESP32 firmware"),
            (
                {
                    let mut v = vec![0u8; 7 * 1024 * 1024 + 1];
                    v[0] = 0xE9;
                    v
                },
                "bigger than the board's",
            ),
        ] {
            let f = fx(&bytes);
            let mut con = Script::default();
            assert_eq!(
                update(
                    &params(&f, server.port, true),
                    &creds(),
                    &mut con,
                    &AtomicBool::new(false)
                )
                .await,
                1
            );
            assert!(con.output().contains(want), "{}", con.output());
        }
        let mut con = Script::default();
        let gone = fx(b"x");
        let mut p = params(&gone, server.port, true);
        let missing = gone.dir.path().join("nope.bin");
        p.file = &missing;
        assert_eq!(
            update(&p, &creds(), &mut con, &AtomicBool::new(false)).await,
            1
        );
        assert!(con.output().starts_with("can't read "), "{}", con.output());
        assert!(log.lock().unwrap().is_empty(), "nothing reached the board");
    }

    #[test]
    fn an_oversize_file_is_refused_by_its_length_and_a_read_is_bounded() {
        let f = fx(&vec![0u8; ota::SLOT_BYTES + 1000]);
        match read_image(&f.file) {
            Err(ReadProblem::Image(ImageProblem::TooBig(n))) => {
                assert_eq!(n, ota::SLOT_BYTES + 1000)
            }
            _ => panic!("an oversize file must be refused before it is read"),
        }
        let ok = fx(&image("1.0.0", 500));
        assert_eq!(read_image(&ok.file).ok().map(|b| b.len()), Some(500));
        // An endless reader stops one byte past the limit.
        let got = read_bounded(std::io::repeat(0), ota::SLOT_BYTES).unwrap();
        assert_eq!(got.len(), ota::SLOT_BYTES + 1);
    }

    #[tokio::test]
    async fn a_bootloader_or_a_lone_magic_byte_never_reaches_the_boards_prompt() {
        let (server, log) = board(0, "x").await;
        let mut bootloader = vec![0u8; 20_000];
        bootloader[0] = 0xE9;
        for bytes in [bootloader, vec![0xE9]] {
            let f = fx(&bytes);
            let mut con = Script::default();
            assert_eq!(
                update(
                    &params(&f, server.port, true),
                    &creds(),
                    &mut con,
                    &AtomicBool::new(false)
                )
                .await,
                1
            );
            assert!(
                con.output().contains("doesn't look like ESP32 firmware"),
                "{}",
                con.output()
            );
        }
        assert!(log.lock().unwrap().is_empty(), "nothing reached the board");
    }

    #[tokio::test]
    async fn a_board_that_is_off_is_told_so_and_nothing_is_queued() {
        let f = fx(&image("0.3.18", 5000));
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let mut con = Script::default();
        assert_eq!(
            update(
                &params(&f, port, true),
                &creds(),
                &mut con,
                &AtomicBool::new(false)
            )
            .await,
            1
        );
        assert!(
            con.output()
                .contains("Nothing was sent or queued: check that it is on and on this network"),
            "{}",
            con.output()
        );
    }

    #[tokio::test]
    async fn another_certificate_gets_neither_the_token_nor_the_image() {
        let f = fx(&image("0.3.18", 5000));
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        let server = dual_board(
            "other",
            move |r| {
                l.lock().unwrap().push(r);
                (200, String::new())
            },
            Arc::new(Mutex::new(String::new())),
        )
        .await;
        let mut con = Script::default();
        assert_eq!(
            update(
                &params(&f, server.port, true),
                &creds(),
                &mut con,
                &AtomicBool::new(false)
            )
            .await,
            1
        );
        assert!(con.output().contains("pair again"), "{}", con.output());
        assert!(log.lock().unwrap().is_empty());
    }

    /// What the person sees and what the board does, in one timeline.
    struct Timeline(Arc<Mutex<Vec<String>>>);

    impl Console for Timeline {
        fn ask(&mut self, _prompt: &str) -> String {
            String::new()
        }
        fn say(&mut self, line: &str) {
            self.0.lock().unwrap().push(format!("say: {line}"));
        }
        fn progress(&mut self, _text: &str) {}
    }

    #[tokio::test]
    async fn the_allow_prompt_is_shown_while_the_board_is_waiting_not_after() {
        let f = fx(&image("0.3.18", 5000));
        let timeline: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let t = timeline.clone();
        let polls = Mutex::new(0usize);
        let server = dual_board(
            "test",
            move |r| match (r.method.as_str(), r.path.as_str()) {
                ("POST", "/update/request") => (
                    200,
                    format!(r#"{{"id":"{GRANT}","state":"asking","wait_s":60}}"#),
                ),
                ("GET", "/update/status") => {
                    let mut n = polls.lock().unwrap();
                    *n += 1;
                    if *n < 3 {
                        return (200, r#"{"state":"asking"}"#.to_string());
                    }
                    // The person taps Allow now: it must already have been told to.
                    t.lock().unwrap().push("board: allowed".to_string());
                    (200, r#"{"state":"allowed"}"#.to_string())
                }
                ("POST", "/update") => (200, "ok".to_string()),
                _ => (404, String::new()),
            },
            Arc::new(Mutex::new("0.3.18".to_string())),
        )
        .await;
        let mut con = Timeline(timeline.clone());
        assert_eq!(
            update(
                &params(&f, server.port, false),
                &creds(),
                &mut con,
                &AtomicBool::new(false)
            )
            .await,
            0
        );
        let events = timeline.lock().unwrap().clone();
        let at = |what: &str| {
            events
                .iter()
                .position(|e| e.contains(what))
                .unwrap_or_else(|| panic!("{what:?} not in {events:?}"))
        };
        let waiting = at("say: waiting for you to tap Allow on the board");
        let granted = at("board: allowed");
        let allowed = at("say: allowed on the board.");
        assert!(
            waiting < granted && granted < allowed,
            "the prompt must come first, then the grant, then the thanks: {events:?}"
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| e.contains("waiting for you to tap"))
                .count(),
            1,
            "said once"
        );
    }

    // ---- check-update -----------------------------------------------------------------------

    struct Github(HashMap<String, Vec<u8>>);

    impl Get for Github {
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

    fn github(tag: &str) -> Github {
        let rel = serde_json::json!([{"tag_name": tag, "assets": [{"name": "bureau.bin", "size": 5,
            "browser_download_url": format!("https://github.com/Georgeos-Development-Good-Morning/Bureau/releases/download/{tag}/bureau.bin"),
            "digest": format!("sha256:{}", "1".repeat(64))}]}]);
        let mut m = HashMap::new();
        m.insert("https://api.github.com/repos/Georgeos-Development-Good-Morning/Bureau/releases?per_page=30".to_string(), serde_json::to_vec(&rel).unwrap());
        Github(m)
    }

    #[tokio::test]
    async fn check_update_reads_the_boards_version_from_its_last_report() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            board_info::diag_path(dir.path()),
            r#"{"firmware":"0.3.17","received_at":1}"#,
        )
        .unwrap();
        let cfg = bureau_core::config::parse("").unwrap();
        let mut con = Script::default();
        let code = check_update(dir.path(), &cfg, &github("v0.3.18"), "", None, &mut con).await;
        assert_eq!(code, 0);
        assert_eq!(
            con.said,
            [
                "releases from Georgeos-Development-Good-Morning/Bureau",
                "board runs 0.3.17 (its last report to the companion)",
                "v0.3.18 is available (the board runs 0.3.17)",
                "not installed: the companion offers it to the board, and the board asks you first",
            ]
        );
    }

    #[tokio::test]
    async fn check_update_without_any_version_says_how_to_give_one() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = bureau_core::config::parse("").unwrap();
        let mut con = Script::default();
        let code = check_update(dir.path(), &cfg, &github("v0.3.18"), "", None, &mut con).await;
        assert_eq!(code, 1);
        assert!(
            con.output().contains(
                "board's version unknown (run the companion for a minute, or pass --board-version)"
            ),
            "{}",
            con.output()
        );
        let mut con = Script::default();
        assert_eq!(
            check_update(
                dir.path(),
                &cfg,
                &github("v0.3.18"),
                "",
                Some("0.3.18"),
                &mut con
            )
            .await,
            0
        );
        assert!(
            con.output().contains("board runs 0.3.18 (given)"),
            "{}",
            con.output()
        );
    }
}
