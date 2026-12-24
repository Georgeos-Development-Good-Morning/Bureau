//! `bureau update <bureau.bin>` and `bureau check-update`.
//!
//! `update` sends the image the person chose, and only after the board's own "Allow?" has been
//! tapped. It never decides anything for the board: the new firmware starts on trial, and is kept
//! once it has run for 30 s on Wi-Fi with its screen working; until then any restart brings the
//! old one back, and without Wi-Fi it stays on trial until the board is restarted. So after the
//! install the board is asked, again and again, which firmware runs and whether it is kept, until
//! `update_fate` can say what became of the update: only "kept" (or the new firmware on a board
//! that doesn't say) is a success.
//!
//! These commands flash a real board. They are never run by a test against real hardware: tests
//! use a fake board in this process (bureau-core's `testing::dual_board`) or the mock board
//! (`bureau-mock-board`), and a person runs them against hardware only when they have said so.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use bureau_core::board_info;
use bureau_core::config::Config;
use bureau_core::link::{BoardLink, Who};
use bureau_core::ota::{
    self, AskParams, Asked, ImageProblem, Upload, ask_board, check_image, image_version, is_signed,
    look_at_board, post_image, sha256_hex,
};
use bureau_core::update_fate::{Fate, Following, Limits, Sighting, Why};
use bureau_core::updates::{self, Settings};
use bureau_core::web::Web;

use crate::console::Console;

pub struct UpdateParams<'a> {
    /// The board, with the credentials it is reached with (read when the update starts, and
    /// again for each sign-in that verifies).
    pub link: BoardLink,
    pub file: &'a Path,
    pub force: bool,
    /// Ask the board which firmware it runs once it has restarted.
    pub verify: bool,
    /// This companion: the board's question names its computer, and the looks that verify sign
    /// in as it.
    pub who: Who,
    pub poll: Duration,
    /// How long to ask what became of the update (`update_fate`), and when a board that is still
    /// the old one has surely restarted.
    pub limits: Limits,
    pub verify_every: Duration,
}

impl UpdateParams<'_> {
    pub const POLL: Duration = ota::POLL;
    pub const VERIFY_EVERY: Duration = Duration::from_secs(3);
}

/// One look at the board may take this long.
const LOOK_WITHIN: Duration = Duration::from_secs(8);

fn percent(sent: usize, total: usize) -> usize {
    (sent * 100).checked_div(total).unwrap_or(100)
}

/// Asks the board what became of the install of `expected` until it is decided (see `update_fate`)
/// and says it. The fate: decided, or `Unknown` once the time is up.
async fn follow(
    p: &UpdateParams<'_>,
    expected: &str,
    before: Option<&str>,
    con: &mut dyn Console,
) -> Fate {
    con.say("waiting for the board to restart...");
    let began = tokio::time::Instant::now();
    let mut following = Following::new(expected, before, p.limits);
    let mut told = Fate::Restarting;
    loop {
        let left = p.limits.decide_within.saturating_sub(began.elapsed());
        let sighting = look_at_board(&p.link, &p.who, left.min(LOOK_WITHIN)).await;
        // A look cut short by the end of the time is no news of the board: it never had its time.
        if !(sighting == Sighting::Absent && began.elapsed() >= p.limits.decide_within) {
            following.see(began.elapsed(), sighting);
        }
        let fate = following.fate(began.elapsed());
        if fate != told && fate != Fate::Restarting {
            con.say(&describe(&fate, expected, p.limits.decide_within));
            told = fate.clone();
        }
        if fate.decided() {
            return fate;
        }
        tokio::time::sleep(p.verify_every).await;
    }
}

/// What the person reads of a fate.
fn describe(fate: &Fate, expected: &str, waited: Duration) -> String {
    let go_back = "Unplug the board and plug it in again to go back to the old firmware.";
    match fate {
        Fate::Restarting => "the board is restarting...".into(),
        Fate::OnTrial => format!(
            "the board runs {expected} on trial: it is kept once it has run for 30 s on Wi-Fi. Asking again..."
        ),
        Fate::Kept => format!("the board runs firmware {expected} and has kept it."),
        Fate::InstalledUntold => format!(
            "the board is back on firmware {expected} (this firmware doesn't say whether it is kept)."
        ),
        Fate::GoneBack(seen) => format!(
            "the board runs {}, not {expected}: the new firmware did not stay and the board went back to the old one. Check its screen.",
            bureau_core::text::printable(seen, 40)
        ),
        Fate::Unknown(why) => {
            let what = match why {
                Why::NoAnswer => format!(
                    "the board didn't come back within {} s. If the new firmware can't get onto Wi-Fi it stays on trial, out of reach, until the board is restarted. {go_back}",
                    waited.as_secs()
                ),
                Why::Mute => format!(
                    "the board answered but never said which firmware it runs (another companion has it?). Check its screen, or run the command again when it is free; {go_back}"
                ),
                Why::StillOnTrial => format!(
                    "the new firmware was still on trial after {} s: it has not been kept. Without Wi-Fi it stays on trial until the board is restarted. {go_back}",
                    waited.as_secs()
                ),
                Why::SameVersion => format!(
                    "the board already ran {expected}, so a board that did not take this image looks the same, and the trial that tells them apart was not seen to end. Check the screen; to be sure, restart the board and look at it. {go_back}"
                ),
                Why::NotSeenBefore => format!(
                    "the board couldn't be asked which firmware it ran before. If that was {expected} too, a board that went back to it looks the same, and the trial that tells them apart was not seen to end. Check the screen; to be sure, restart the board and look at it. {go_back}"
                ),
                Why::NoRestart => {
                    "the board still runs the old firmware and was not seen restarting. Check its screen."
                        .to_string()
                }
            };
            format!("couldn't tell what became of the update: {what}")
        }
    }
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
pub async fn update(p: &UpdateParams<'_>, con: &mut dyn Console, cancel: &AtomicBool) -> i32 {
    let http = match p.link.http().await {
        Ok(h) => h,
        Err(e) => {
            con.say(&format!("credentials: {e}"));
            return 1;
        }
    };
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
    let version = image_version(&image);
    let ask = AskParams {
        version: version.clone().unwrap_or_default(),
        computer: bureau_core::board_slots::fit(
            &p.who.computer,
            bureau_core::board_slots::COMPUTER_NAME,
        )
        .to_string(),
        force: p.force,
        source: String::new(),
        sha256: Some(sha256_hex(&image)),
    };
    // The version it runs now: an install of that same version can't be told from a board that
    // did not take it (`update_fate`).
    let before = match (p.verify, &version) {
        (true, Some(_)) => match look_at_board(&p.link, &p.who, LOOK_WITHIN).await {
            Sighting::Running { firmware, .. } => Some(firmware),
            _ => None,
        },
        _ => None,
    };
    // Said from inside the callback: the person must read it while the board is waiting for
    // the tap, not after it is over.
    let asked = {
        let mut on_wait = || con.say("waiting for you to tap Allow on the board (60 s)...");
        ask_board(&http, &ask, p.poll, &mut on_wait, cancel).await
    };
    match &asked {
        Asked::Allowed(_) => con.say("allowed on the board."),
        Asked::Unsupported => con.say(
            "note: this board's firmware is from before updates asked for a tap; sending directly.",
        ),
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
    }
    let Some(grant) = asked.grant() else {
        return 1; // said above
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
            &image,
            grant,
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
                    if follow(p, &expected, before.as_deref(), con)
                        .await
                        .is_success()
                    {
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
    get: &Web,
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
    let out = updates::find(get, &settings.repo, github_token, version.as_deref()).await;
    let (lines, code) = updates::report(&settings.repo, version.as_deref(), source, &out);
    for line in lines {
        con.say(&line);
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;
    use bureau_core::credentials::Credentials;
    use bureau_core::secrets::Token;
    use bureau_core::testing::{FakeReleases, HttpRequest, dual_board, fixture_cert};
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
            link: BoardLink::with_credentials("127.0.0.1", port, creds()),
            file: &f.file,
            force: false,
            verify,
            who: Who {
                computer: "LAPTOP".into(),
                version: "0.3.0".into(),
                os: "windows".into(),
            },
            poll: Duration::from_millis(10),
            limits: Limits {
                decide_within: Duration::from_secs(5),
                restart_within: Duration::from_secs(5),
            },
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
            "the board is back on firmware 0.3.18 (this firmware doesn't say whether it is kept).",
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
        // This board is never seen away, so its restart is taken to have fallen between two looks.
        p.limits.restart_within = Duration::ZERO;
        let mut con = Script::default();
        assert_eq!(update(&p, &mut con, &AtomicBool::new(false)).await, 1);
        assert!(
            con.output().contains("the board runs 0.3.17, not 0.3.18"),
            "{}",
            con.output()
        );
    }

    // ---- what became of the update, played out against a board that changes as time goes by ----

    use bureau_core::testing::{BoardSays, dual_board_saying};

    /// A board that takes the image and then says what `script` has it say at each moment (ms
    /// after the install); `update` is run against it.
    async fn endings(script: Vec<(u64, BoardSays)>, limits: Limits) -> (i32, String) {
        let f = fx(&image("0.3.18", 5000));
        let installed = Arc::new(Mutex::new(None::<std::time::Instant>));
        let says = Arc::new(Mutex::new(BoardSays {
            firmware: Arc::new(Mutex::new("0.3.17".to_string())),
            ..BoardSays::default()
        }));
        let script_first = script
            .iter()
            .find(|(from, _)| *from == 0)
            .map(|(_, s)| s.clone());
        let (at, current, steps) = (installed.clone(), says.clone(), script);
        // The script is read as time goes by, once the image is in.
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(10)).await;
                let Some(since) = *at.lock().unwrap() else {
                    continue;
                };
                let now = since.elapsed().as_millis() as u64;
                if let Some((_, step)) = steps.iter().rev().find(|(from, _)| *from <= now) {
                    *current.lock().unwrap() = step.clone();
                }
            }
        });
        let (at, now) = (installed.clone(), says.clone());
        let first = script_first.clone();
        let server = dual_board_saying(
            "test",
            move |r| match (r.method.as_str(), r.path.as_str()) {
                ("POST", "/update/request") => (
                    200,
                    format!(r#"{{"id":"{GRANT}","state":"allowed","wait_s":60}}"#),
                ),
                ("POST", "/update") => {
                    // The board is what the script says at its start from the instant it has
                    // the image, not from the script's next tick.
                    if let Some(step) = &first {
                        *now.lock().unwrap() = step.clone();
                    }
                    *at.lock().unwrap() = Some(std::time::Instant::now());
                    (200, "ok, restarting".to_string())
                }
                _ => (404, String::new()),
            },
            says,
        )
        .await;
        let mut p = params(&f, server.port, true);
        p.limits = limits;
        p.verify_every = Duration::from_millis(30);
        let mut con = Script::default();
        let code = update(&p, &mut con, &AtomicBool::new(false)).await;
        (code, con.output())
    }

    fn says(firmware: &str, trial: Option<bool>) -> BoardSays {
        BoardSays {
            firmware: Arc::new(Mutex::new(firmware.to_string())),
            trial,
            ..BoardSays::default()
        }
    }

    fn away() -> BoardSays {
        BoardSays {
            away: true,
            ..says("", None)
        }
    }

    fn quick() -> Limits {
        Limits {
            decide_within: Duration::from_millis(2500),
            restart_within: Duration::from_millis(1500),
        }
    }

    #[tokio::test]
    async fn an_update_on_trial_is_asked_about_until_it_is_kept() {
        let (code, out) = endings(
            vec![
                (0, away()),
                (300, says("0.3.18", Some(true))),
                (900, says("0.3.18", Some(false))),
            ],
            quick(),
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("on trial"), "{out}");
        assert!(out.contains("has kept it"), "{out}");
    }

    #[tokio::test]
    async fn an_update_that_stays_on_trial_is_not_a_success_and_says_how_to_go_back() {
        let (code, out) = endings(
            vec![(0, away()), (300, says("0.3.18", Some(true)))],
            Limits {
                decide_within: Duration::from_millis(2500),
                ..quick()
            },
        )
        .await;
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("still on trial"), "{out}");
        assert!(
            out.contains("nplug the board and plug it in again to go back to the old firmware"),
            "{out}"
        );
        assert!(
            !out.contains("by itself"),
            "no promise of a rollback: {out}"
        );
    }

    #[tokio::test]
    async fn a_board_that_comes_back_on_the_old_firmware_after_its_restart_has_gone_back() {
        let (code, out) = endings(
            vec![(0, away()), (400, says("0.3.17", Some(false)))],
            quick(),
        )
        .await;
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("the board runs 0.3.17, not 0.3.18"), "{out}");
    }

    #[tokio::test]
    async fn the_old_firmware_seen_before_the_restart_is_not_gone_back() {
        // Still the old one for the first moments (the install is answered before the restart),
        // then away, then the new one kept.
        let (code, out) = endings(
            vec![
                (0, says("0.3.17", Some(false))),
                (300, away()),
                (600, says("0.3.18", Some(false))),
            ],
            quick(),
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert!(!out.contains("did not stay"), "{out}");
    }

    #[tokio::test]
    async fn the_new_firmware_and_then_the_old_is_gone_back() {
        let (code, out) = endings(
            vec![
                (0, away()),
                (300, says("0.3.18", Some(true))),
                (900, says("0.3.17", Some(false))),
            ],
            quick(),
        )
        .await;
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("went back to the old one"), "{out}");
    }

    #[tokio::test]
    async fn busy_is_an_answer_only_when_it_names_the_firmware() {
        // Busy during the trial with the firmware and its trial: asked again, then kept.
        let busy = |trial| BoardSays {
            busy: true,
            names_firmware: true,
            ..says("0.3.18", Some(trial))
        };
        let (code, out) = endings(
            vec![(0, away()), (300, busy(true)), (900, busy(false))],
            quick(),
        )
        .await;
        assert_eq!(code, 0, "{out}");
        // Busy without it says nothing: never success.
        let mute = BoardSays {
            busy: true,
            ..says("", None)
        };
        let (code, out) = endings(
            vec![(0, away()), (300, mute)],
            Limits {
                decide_within: Duration::from_millis(1200),
                ..quick()
            },
        )
        .await;
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("never said which firmware"), "{out}");
    }

    #[test]
    fn a_reinstall_of_the_same_version_says_why_it_cannot_tell() {
        let text = describe(
            &Fate::Unknown(Why::SameVersion),
            "0.3.18",
            Duration::from_secs(240),
        );
        assert!(text.contains("already ran 0.3.18"), "{text}");
        assert!(
            text.contains("nplug the board and plug it in again"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn a_board_that_never_returns_is_unknown_never_a_success() {
        let (code, out) = endings(
            vec![(0, away())],
            Limits {
                decide_within: Duration::from_millis(1200),
                ..quick()
            },
        )
        .await;
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("didn't come back"), "{out}");
        assert!(
            out.contains("nplug the board and plug it in again"),
            "{out}"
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
        // The old firmware, until the image is in.
        let firmware = Arc::new(Mutex::new("0.3.17".to_string()));
        let fw = firmware.clone();
        let server = dual_board(
            "test",
            move |r| {
                l.lock().unwrap().push(r.clone());
                if r.path == "/update/request" {
                    (404, String::new())
                } else {
                    *fw.lock().unwrap() = "0.3.18".to_string();
                    (200, "done".into())
                }
            },
            firmware,
        )
        .await;
        let mut con = Script::default();
        assert_eq!(
            update(
                &params(&f, server.port, true),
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
        assert_eq!(update(&p, &mut con, &AtomicBool::new(false)).await, 1);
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
            update(&params(&f, port, true), &mut con, &AtomicBool::new(false)).await,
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

    fn github(tag: &str) -> Web {
        FakeReleases::of("Georgeos-Development-Good-Morning/Bureau")
            .publish(tag, &[("bureau.bin", b"image")])
            .web()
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
                "not installed: download bureau.bin from the release, then run `bureau update <bureau.bin>` (the board asks you first)",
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
