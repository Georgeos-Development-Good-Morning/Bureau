//! The Runtime against the mock board (`bureau-mock-board`) over wss, through its interface
//! alone: `start_with` with a Board link, then what `Running` reports. Credentials are handed
//! to the link (or kept in an in-memory keychain), never read from the environment or the
//! computer's keychain.

#[path = "../../bureau-cli/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::time::Duration;

use bureau_core::config::{self, Config};
use bureau_core::credentials::{Credentials, resolve};
use bureau_core::keyring::{Keyring, MemoryStore};
use bureau_core::link::{BoardLink, LinkError, Remedy};
use bureau_core::lock::{InstanceLock, LOCK_NAME};
use bureau_core::secrets::{KEYRING_SERVICE, Secrets};
use bureau_core::tls::load_cert;
use bureau_runtime::{Cancel, Running, Status, Stopped};
use common::{Mock, start_mock};

/// Long enough for a debug build on a busy machine; every wait ends as soon as its state shows.
const WITHIN: Duration = Duration::from_secs(20);

/// Nothing configured: no feed reaches the internet, no light is looked for.
fn empty_config() -> Config {
    config::parse("").unwrap()
}

/// The mock board (token `dev`) and the credentials it accepts: its certificate pinned, `token`.
fn board(tmp: &Path, token: &str) -> (Mock, Credentials) {
    let mock = start_mock(tmp, false, &["--token", "dev"]);
    let pinned = tmp.join("pinned");
    std::fs::create_dir_all(&pinned).unwrap();
    std::fs::copy(
        mock.tls_dir.join("board.crt"),
        pinned.join("board-cert.pem"),
    )
    .unwrap();
    let (_, pin) = load_cert(&pinned).unwrap().expect("the pinned certificate");
    let creds = resolve(None, Some(pin), Some(token.into())).unwrap();
    (mock, creds)
}

/// A config folder of its own (each companion has its own `companion.lock`).
fn folder(tmp: &Path, name: &str) -> std::path::PathBuf {
    let dir = tmp.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Waits until the status is one `want` accepts, and returns it.
async fn until(running: &Running, what: &str, want: impl Fn(&Status) -> bool) -> Status {
    let mut rx = running.updates();
    let seen = tokio::time::timeout(WITHIN, async {
        loop {
            let now = rx.borrow_and_update().clone();
            if want(&now) {
                return Some(now);
            }
            if rx.changed().await.is_err() {
                let last = rx.borrow().clone();
                return want(&last).then_some(last);
            }
        }
    })
    .await;
    match seen {
        Ok(Some(status)) => status,
        _ => panic!(
            "timed out waiting for {what}; the status is {:?}",
            running.status()
        ),
    }
}

async fn stopped(running: &Running) -> Stopped {
    tokio::time::timeout(WITHIN, running.stopped())
        .await
        .expect("it stops")
}

fn lock_is_held(dir: &Path) -> bool {
    InstanceLock::acquire(&dir.join(LOCK_NAME))
        .unwrap()
        .is_none()
}

/// Whether `companion.lock` is free, or becomes free within a moment. The moment: the tests
/// run in parallel and start processes (the mock board, `kill`), and a child shares this
/// process's open files from its fork until its exec, the lock file's among them.
fn lock_is_released(dir: &Path) -> bool {
    let until = std::time::Instant::now() + Duration::from_secs(1);
    while lock_is_held(dir) {
        if std::time::Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_signs_in_and_says_so_and_a_cancel_stops_it_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let (mock, creds) = board(tmp.path(), "dev");
    let dir = folder(tmp.path(), "companion");
    let link = BoardLink::with_credentials("127.0.0.1", mock.port, creds);
    let cancel = Cancel::new();
    let running = bureau_runtime::start_with(&dir, empty_config(), link, cancel.clone());

    let status = until(&running, "signed in", |s| {
        matches!(s, Status::SignedIn { .. })
    })
    .await;
    assert_eq!(
        status,
        Status::SignedIn {
            firmware: Some("mock".into())
        }
    );
    let live = running.live();
    assert_eq!(live.firmware.as_deref(), Some("mock"));
    assert!(live.connected_for_s.is_some(), "the session is noted");
    assert!(lock_is_held(&dir), "it holds companion.lock while it runs");
    let claude = running
        .integrations()
        .into_iter()
        .find(|r| r.name == "Claude")
        .expect("every integration's report, on or not");
    assert_eq!(
        claude.state,
        bureau_providers::integration::State::NotConfigured
    );

    cancel.cancel();
    assert_eq!(stopped(&running).await, Stopped::Cancelled);
    assert_eq!(running.status(), Status::Stopped(Stopped::Cancelled));
    assert!(lock_is_released(&dir), "the lock goes with it");
    assert_eq!(running.live().connected_for_s, None, "the session is over");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_companion_taking_the_board_is_reported_as_busy() {
    let tmp = tempfile::tempdir().unwrap();
    let (mock, creds) = board(tmp.path(), "dev");
    let link = BoardLink::with_credentials("127.0.0.1", mock.port, creds);
    let (first_dir, second_dir) = (folder(tmp.path(), "first"), folder(tmp.path(), "second"));
    let cancel = Cancel::new();
    let first =
        bureau_runtime::start_with(&first_dir, empty_config(), link.clone(), cancel.clone());
    until(&first, "the first signed in", |s| {
        matches!(s, Status::SignedIn { .. })
    })
    .await;

    // Another companion (another computer, as far as the board knows) signs in: it takes the
    // board, and the first one says who has it and waits.
    let second = bureau_runtime::start_with(&second_dir, empty_config(), link, cancel.clone());
    until(&second, "the second signed in", |s| {
        matches!(s, Status::SignedIn { .. })
    })
    .await;
    let Status::Busy(who) = until(&first, "busy", |s| matches!(s, Status::Busy(_))).await else {
        unreachable!()
    };
    assert!(who.contains("another companion"), "{who}");

    cancel.cancel();
    assert_eq!(stopped(&first).await, Stopped::Cancelled);
    assert_eq!(stopped(&second).await, Stopped::Cancelled);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_token_says_pair_again() {
    let tmp = tempfile::tempdir().unwrap();
    let (mock, creds) = board(tmp.path(), "not-the-token");
    let dir = folder(tmp.path(), "companion");
    let link = BoardLink::with_credentials("127.0.0.1", mock.port, creds);
    let cancel = Cancel::new();
    let running = bureau_runtime::start_with(&dir, empty_config(), link, cancel.clone());

    let Status::CantSignIn(why) = until(&running, "can't sign in", |s| {
        matches!(s, Status::CantSignIn(_))
    })
    .await
    else {
        unreachable!()
    };
    assert!(matches!(why, LinkError::Refused(_)), "{why:?}");
    assert_eq!(why.remedy(), Remedy::Pair, "the remedy is to pair again");

    cancel.cancel();
    assert_eq!(stopped(&running).await, Stopped::Cancelled);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn not_paired_says_so_and_keeps_looking_until_cancelled() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = folder(tmp.path(), "companion");
    // An empty keychain of its own: nothing is paired, and the computer's is never read.
    let secrets = Secrets::new(
        Some(Keyring::new(MemoryStore::default(), KEYRING_SERVICE)),
        |_| None,
    );
    let link = BoardLink::new(&dir, &empty_config().board).with_secrets(secrets);
    let cancel = Cancel::new();
    let running = bureau_runtime::start_with(&dir, empty_config(), link, cancel.clone());

    let status = until(&running, "can't sign in", |s| {
        matches!(s, Status::CantSignIn(_))
    })
    .await;
    assert_eq!(status, Status::CantSignIn(LinkError::NotPaired));
    assert_eq!(LinkError::NotPaired.remedy(), Remedy::Pair);

    cancel.cancel();
    assert_eq!(stopped(&running).await, Stopped::Cancelled);
    assert!(lock_is_released(&dir));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreachable_board_is_retried_until_cancelled() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, creds) = board(tmp.path(), "dev");
    let dir = folder(tmp.path(), "companion");
    // A port nothing listens on: bind one, then let it go.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let link = BoardLink::with_credentials("127.0.0.1", port, creds);
    let cancel = Cancel::new();
    let running = bureau_runtime::start_with(&dir, empty_config(), link, cancel.clone());

    let Status::Retrying(why) =
        until(&running, "retrying", |s| matches!(s, Status::Retrying(_))).await
    else {
        unreachable!()
    };
    assert!(why.contains("couldn't reach the board"), "{why}");

    cancel.cancel();
    assert_eq!(stopped(&running).await, Stopped::Cancelled);
    assert!(lock_is_released(&dir));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lock_held_by_another_companion_is_already_running_and_nothing_starts() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut mock, creds) = board(tmp.path(), "dev");
    let dir = folder(tmp.path(), "companion");
    let _other = InstanceLock::acquire(&dir.join(LOCK_NAME))
        .unwrap()
        .expect("free to take");
    let link = BoardLink::with_credentials("127.0.0.1", mock.port, creds);
    let running = bureau_runtime::start_with(&dir, empty_config(), link, Cancel::new());

    // Said at once, as a reason (no stderr): the caller decides how to show it.
    assert_eq!(running.status(), Status::Stopped(Stopped::AlreadyRunning));
    assert_eq!(stopped(&running).await, Stopped::AlreadyRunning);
    assert_eq!(
        Stopped::AlreadyRunning.to_string(),
        bureau_core::lock::already_running()
    );
    mock.drain(Duration::from_millis(500));
    assert!(
        !mock.lines.iter().any(|l| l.contains("hello")),
        "it never reached the board: {:?}",
        mock.lines
    );
}
