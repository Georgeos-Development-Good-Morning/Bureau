//! Pairing and firmware updates against the mock board (`crates/bureau-mock-board`): the Rust
//! code and the fake board that stands in for the firmware agree on
//! the certificate's fingerprint, the pairing conversation, the update conversation and what the
//! board runs afterwards. Library level, with an in-memory keychain: the real Credential Manager
//! is never touched, and no hardware is.
//!
//! See tests/common for how the mock board is found and started.

mod common;

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use bureau_core::credentials::{self, Credentials};
use bureau_core::keyring::{Keyring, MemoryStore};
use bureau_core::link::{BoardLink, LinkError};
use bureau_core::ota::{self, AskParams, Asked, Upload, board_firmware, sha256_hex};
use bureau_core::pairing::{PairError, request_token, save_pairing};
use bureau_core::peek::peek_certificate;
use bureau_core::tls::{fingerprint, load_cert};
use common::{Mock, start_mock};

const CODE: &str = "482913";
const LIMIT: Duration = Duration::from_secs(10);

fn image(version: &str, len: usize) -> Vec<u8> {
    let mut im = vec![0u8; len];
    im[0] = 0xE9;
    im[32..36].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
    im[48..48 + version.len()].copy_from_slice(version.as_bytes());
    im
}

/// Pairs with the mock and returns what `bureau run` would load afterwards.
async fn paired(mock: &Mock, dir: &std::path::Path) -> Credentials {
    let pin = peek_certificate("127.0.0.1", mock.port, LIMIT)
        .await
        .unwrap();
    let token = request_token(
        "127.0.0.1",
        mock.port,
        &pin,
        CODE,
        "TEST-PC",
        "0.3.0",
        "linux",
        LIMIT,
    )
    .await
    .unwrap();
    let keys = Keyring::new(MemoryStore::default(), "bureau");
    save_pairing(dir, &token, &pin, &keys).unwrap();
    let raw = keys.get("board-token").unwrap().unwrap();
    credentials::resolve(
        Some(&raw),
        load_cert(dir).unwrap().map(|(_, der)| der),
        None,
    )
    .unwrap()
}

#[tokio::test]
async fn pairing_agrees_with_the_mock_board() {
    let tmp = tempfile::tempdir().unwrap();
    let mock = start_mock(
        tmp.path(),
        false,
        &["--pair-code", CODE, "--firmware", "0.3.17"],
    );
    let pin = peek_certificate("127.0.0.1", mock.port, LIMIT)
        .await
        .unwrap();
    assert_eq!(
        fingerprint(&pin),
        mock.fingerprint(),
        "both sides fingerprint the certificate the same way"
    );

    let wrong = request_token(
        "127.0.0.1",
        mock.port,
        &pin,
        "000000",
        "TEST-PC",
        "0.3.0",
        "linux",
        LIMIT,
    )
    .await;
    assert!(
        matches!(wrong, Err(PairError::Refused { ref code, .. }) if code == "bad_code"),
        "{wrong:?}"
    );

    let creds = paired(&mock, tmp.path()).await;
    assert_eq!(creds.token.expose().len(), 64);
    // The paired token signs in over the pinned connection: the board that issued it welcomes it.
    let fw = board_firmware(
        &BoardLink::with_credentials("127.0.0.1", mock.port, creds.clone()),
        "0.3.0",
        "TEST-PC",
        LIMIT,
        Duration::from_millis(200),
    )
    .await;
    assert_eq!(fw, Ok(Some("0.3.17".into())));
    // A code is good once: pairing again with it is refused as the firmware refuses it.
    let again = request_token(
        "127.0.0.1",
        mock.port,
        &pin,
        CODE,
        "TEST-PC",
        "0.3.0",
        "linux",
        LIMIT,
    )
    .await;
    assert!(
        matches!(again, Err(PairError::Refused { ref code, .. }) if code == "pair_closed"),
        "{again:?}"
    );
}

async fn conversation(
    mock: &Mock,
    creds: &Credentials,
    im: &[u8],
    force: bool,
) -> (Asked, Option<Upload>) {
    let http = BoardLink::with_credentials("127.0.0.1", mock.ota_port.unwrap(), creds.clone())
        .http()
        .await
        .unwrap();
    let ask = AskParams {
        version: ota::image_version(im).unwrap_or_default(),
        computer: "TEST-PC".into(),
        force,
        source: String::new(),
        sha256: Some(sha256_hex(im)),
    };
    let cancel = AtomicBool::new(false);
    let asked = ota::ask_board(&http, &ask, Duration::from_millis(20), &mut || {}, &cancel).await;
    let upload = match &asked {
        Asked::Allowed(g) => Some(
            ota::post_image(
                &http,
                im,
                g,
                force,
                Duration::from_secs(30),
                &mut |_| {},
                &cancel,
            )
            .await,
        ),
        Asked::Unsupported => Some(
            ota::post_image(
                &http,
                im,
                "",
                force,
                Duration::from_secs(30),
                &mut |_| {},
                &cancel,
            )
            .await,
        ),
        _ => None,
    };
    (asked, upload)
}

#[tokio::test]
async fn an_update_is_asked_allowed_installed_and_the_board_runs_it() {
    let tmp = tempfile::tempdir().unwrap();
    let mock = start_mock(
        tmp.path(),
        true,
        &[
            "--pair-code",
            CODE,
            "--firmware",
            "0.3.17",
            "--ota-answer-after",
            "2",
        ],
    );
    let creds = paired(&mock, tmp.path()).await;
    let im = image("0.3.18", 50_000);
    let (asked, upload) = conversation(&mock, &creds, &im, false).await;
    assert!(matches!(asked, Asked::Allowed(_)), "{asked:?}");
    assert!(
        matches!(upload, Some(Upload::Installed(ref t)) if t.contains("restarting")),
        "{upload:?}"
    );
    let fw = board_firmware(
        &BoardLink::with_credentials("127.0.0.1", mock.port, creds.clone()),
        "0.3.0",
        "TEST-PC",
        LIMIT,
        Duration::from_millis(200),
    )
    .await;
    assert_eq!(
        fw,
        Ok(Some("0.3.18".into())),
        "the mock board now says it runs the new firmware"
    );
}

#[tokio::test]
async fn the_boards_no_and_its_refusals_reach_the_client_as_the_firmware_words_them() {
    // Denied on the board.
    let tmp = tempfile::tempdir().unwrap();
    let mock = start_mock(
        tmp.path(),
        true,
        &[
            "--pair-code",
            CODE,
            "--firmware",
            "0.3.17",
            "--ota-answer",
            "deny",
        ],
    );
    let creds = paired(&mock, tmp.path()).await;
    let (asked, upload) = conversation(&mock, &creds, &image("0.3.18", 5000), false).await;
    assert_eq!((asked, upload), (Asked::Denied, None));
    drop(mock);

    // Allowed, but the image is older than the board's firmware: refused with the firmware's text.
    let tmp = tempfile::tempdir().unwrap();
    let mock = start_mock(
        tmp.path(),
        true,
        &["--pair-code", CODE, "--firmware", "0.3.17"],
    );
    let creds = paired(&mock, tmp.path()).await;
    let (_, upload) = conversation(&mock, &creds, &image("0.3.10", 5000), false).await;
    assert!(
        matches!(upload, Some(Upload::Rejected(ref t)) if t.contains("older than this firmware")),
        "{upload:?}"
    );
    // The same image with the downgrade asked for (and so approved) goes in.
    let (_, upload) = conversation(&mock, &creds, &image("0.3.10", 5000), true).await;
    assert!(matches!(upload, Some(Upload::Installed(_))), "{upload:?}");
    drop(mock);

    // A board from before the question: the image is sent directly.
    let tmp = tempfile::tempdir().unwrap();
    let mock = start_mock(
        tmp.path(),
        true,
        &[
            "--pair-code",
            CODE,
            "--firmware",
            "0.3.17",
            "--ota-legacy",
            "--no-ota-confirm",
        ],
    );
    let creds = paired(&mock, tmp.path()).await;
    let (asked, upload) = conversation(&mock, &creds, &image("0.3.18", 5000), false).await;
    assert_eq!(asked, Asked::Unsupported);
    assert!(matches!(upload, Some(Upload::Installed(_))), "{upload:?}");
}

/// `bureau update` against the mock board's real trial (restart, the session dropped, `trial: true`
/// for a while, then the ending): what it concludes and the exit code.
async fn update_ending(ending: &[&str]) -> (i32, String) {
    use bureau_cli::console::Console;
    use bureau_core::update_fate::Limits;
    struct Said(Vec<String>);
    impl Console for Said {
        fn ask(&mut self, _prompt: &str) -> String {
            String::new()
        }
        fn say(&mut self, line: &str) {
            self.0.push(line.to_string());
        }
        fn progress(&mut self, _text: &str) {}
    }
    let tmp = tempfile::tempdir().unwrap();
    let mut args = vec!["--pair-code", CODE, "--firmware", "0.3.17"];
    args.extend_from_slice(&["--ota-away", "0.4", "--ota-trial", "0.8"]);
    args.extend_from_slice(ending);
    let mock = start_mock(tmp.path(), true, &args);
    let creds = paired(&mock, tmp.path()).await;
    let file = tmp.path().join("bureau.bin");
    std::fs::write(&file, image("0.3.18", 5000)).unwrap();
    let params = bureau_cli::firmware::UpdateParams {
        link: BoardLink::with_credentials("127.0.0.1", mock.port, creds),
        file: &file,
        force: false,
        verify: true,
        computer: "TEST-PC",
        version: "0.3.0",
        poll: Duration::from_millis(20),
        limits: Limits {
            decide_within: Duration::from_secs(5),
            restart_within: Duration::from_secs(3),
        },
        verify_every: Duration::from_millis(60),
    };
    let mut said = Said(Vec::new());
    let code = bureau_cli::firmware::update(&params, &mut said, &AtomicBool::new(false)).await;
    (code, said.0.join("\n"))
}

#[tokio::test]
async fn an_update_the_board_keeps_after_its_trial_is_a_success() {
    let (code, out) = update_ending(&["--ota-ending", "kept"]).await;
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("on trial") && out.contains("has kept it"),
        "{out}"
    );
}

#[tokio::test]
async fn a_board_that_crashes_during_its_trial_has_gone_back_not_a_success() {
    let (code, out) = update_ending(&["--ota-ending", "crashes"]).await;
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("the board runs 0.3.17, not 0.3.18"), "{out}");
}

#[tokio::test]
async fn a_board_that_never_returns_or_stays_on_trial_is_never_a_success() {
    let (code, out) = update_ending(&["--ota-ending", "vanishes"]).await;
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("didn't come back"), "{out}");
    let (code, out) = update_ending(&["--ota-ending", "no-wifi"]).await;
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("still on trial"), "{out}");
}

#[tokio::test]
async fn the_pinned_certificate_is_all_the_update_trusts() {
    let tmp = tempfile::tempdir().unwrap();
    let a = start_mock(tmp.path(), true, &["--pair-code", CODE]);
    let creds = paired(&a, tmp.path()).await;
    // Another board (another certificate) on the same credentials: nothing is sent to it.
    let other_dir = tempfile::tempdir().unwrap();
    let b = start_mock(other_dir.path(), true, &["--pair-code", CODE]);
    let http = BoardLink::with_credentials("127.0.0.1", b.ota_port.unwrap(), creds.clone())
        .http()
        .await
        .unwrap();
    let got = http
        .get("/update/status", &[], Duration::from_secs(5))
        .await;
    assert!(matches!(got, Err(LinkError::Certificate)), "{got:?}");
}
