//! The countdowns and lyrics feeds against the Python mock board over wss, which checks each
//! message as the board would (`mock_board.CHECKS`). Needs uv: run with
//! `cargo test -p bureau-cli -- --include-ignored`. The real lyrics service is never called: the
//! lyrics test asks a fake LRCLIB.

mod common;

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bureau_core::actions::{ActionError, MediaCommand};
use bureau_core::cover::CoverSignal;
use bureau_core::credentials::resolve;
use bureau_core::feed::{FeedSet, spec};
use bureau_core::link;
use bureau_core::protocol::{Hello, hello};
use bureau_core::session::{self, Extras};
use bureau_core::tls::load_cert;
use bureau_providers::handler::CompanionHandler;
use bureau_providers::lyrics::{Lrclib, Lyrics, LyricsConfig, LyricsFeed};
use bureau_providers::web::{SystemClock, WebError, WebGet};
use bureau_providers::{MediaFeed, MediaProvider, MediaSent, MediaState, NowPlaying};
use common::{Kill, Mock, start_mock};

/// Days to look ahead for the countdowns test: its events are far in the future, so the test
/// needs no clock.
const FAR_DAYS: u32 = 2_000_000;

/// What the mock board printed for `kind`: its lines look like `12:00:01 countdowns {...}`.
fn kind(line: &str) -> Option<&str> {
    line.split_whitespace().nth(1)
}

fn capabilities(mock: &Mock) -> String {
    mock.lines
        .iter()
        .find_map(|l| l.split_once("capabilities: ").map(|(_, c)| c.to_string()))
        .expect("the mock board printed the capabilities")
}

/// Starts `bureau run` with `config` (after its `[board]` section) for `secs` seconds.
fn run_for(secs: u64, config: &str) -> Mock {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let mut mock = start_mock(tmp.path(), false, &["--token", "dev"]);
    let (port, tls_dir) = (mock.port, mock.tls_dir.clone());
    std::fs::copy(tls_dir.join("board.crt"), config_dir.join("board-cert.pem")).unwrap();
    std::fs::write(
        config_dir.join("config.toml"),
        format!("[board]\nhost = \"127.0.0.1\"\ntls_port = {port}\n\n{config}"),
    )
    .unwrap();
    let companion = Command::new(env!("CARGO_BIN_EXE_bureau"))
        .arg("run")
        .env("BUREAU_CONFIG_DIR", &config_dir)
        .env("BUREAU_TOKEN", "dev")
        .env("RUST_LOG", "info")
        .spawn()
        .unwrap();
    let companion = Kill {
        child: companion,
        group: false,
    };
    mock.drain(Duration::from_secs(secs));
    drop(companion);
    mock
}

#[test]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
fn run_sends_countdowns_the_mock_board_accepts() {
    // Dates only: no calendar address, so nothing is fetched. Two events out of order in the
    // file, one repeated, and one without a date (left out).
    let mock = run_for(
        5,
        &format!(
            "[countdowns]\ndays = {FAR_DAYS}\n\n\
             [[countdowns.events]]\ntitle = \"Second launch\"\ndate = 2999-12-31\n\n\
             [[countdowns.events]]\ntitle = \"First launch\"\ndate = \"2999-12-15\"\n\n\
             [[countdowns.events]]\ntitle = \"First launch\"\ndate = 2999-12-15\n\n\
             [[countdowns.events]]\ntitle = \"No date\"\n"
        ),
    );
    let all = mock.lines.join("\n");
    let caps = capabilities(&mock);
    assert!(
        caps.contains("countdowns"),
        "countdowns not advertised: {caps}"
    );
    let rows: Vec<_> = mock
        .lines
        .iter()
        .filter(|l| kind(l) == Some("countdowns"))
        .collect();
    assert!(
        !rows.is_empty(),
        "the mock board saw no `countdowns` message:\n{all}"
    );
    let (first, second) = (
        rows[0].find("First launch").expect("the soonest event"),
        rows[0].find("Second launch").expect("the other event"),
    );
    assert!(first < second, "soonest first: {}", rows[0]);
    assert_eq!(
        rows[0].matches("First launch").count(),
        1,
        "a repeat is shown once"
    );
    assert!(!rows[0].contains("No date"), "{}", rows[0]);
    assert!(
        !all.contains("PROTOCOL VIOLATION"),
        "the mock board found a problem:\n{all}"
    );
}

/// No `[countdowns]` events or feeds and `lyrics = false`: neither capability is sent and no such
/// message is (hidden, never zero).
#[test]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
fn run_without_countdowns_or_lyrics_sends_neither_capability_nor_message() {
    let mock = run_for(4, "[media]\nlyrics = false\n\n[countdowns]\ndays = 30\n");
    let caps = capabilities(&mock);
    assert!(
        !caps.contains("countdowns") && !caps.contains("media.lyrics"),
        "{caps}"
    );
    let all = mock.lines.join("\n");
    assert!(
        !mock
            .lines
            .iter()
            .any(|l| matches!(kind(l), Some("countdowns" | "lyrics"))),
        "{all}"
    );
}

/// A track that plays from the moment the test starts: its position follows the real clock.
struct Player {
    since: Instant,
}

impl MediaProvider for Player {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["media"]
    }
    fn now_playing(&self) -> NowPlaying {
        NowPlaying {
            playing: true,
            title: Some("Song".into()),
            artist: Some("Band".into()),
            album: Some("Album".into()),
            position_s: Some(self.since.elapsed().as_secs() as i64),
            duration_s: Some(120),
            ..NowPlaying::default()
        }
    }
    fn control(&self, _c: MediaCommand) -> Result<(), ActionError> {
        Ok(())
    }
}

/// LRCLIB's `/api/get`, answered with one synced record; keeps what it was asked.
struct FakeLrclib(Mutex<Vec<String>>);

impl WebGet for FakeLrclib {
    fn get(
        &self,
        url: &str,
        _headers: &[(&str, &str)],
        _max_bytes: usize,
        _timeout: Duration,
    ) -> Result<Vec<u8>, WebError> {
        self.0.lock().unwrap().push(url.to_string());
        Ok(
            br#"{"syncedLyrics":"[00:01.00]first line\n[00:03.00]second line\n[00:20.00]much later"}"#
                .to_vec(),
        )
    }
}

/// The media feed and the lyrics feed built as `bureau run` builds them, over a made-up player and
/// a fake LRCLIB, in a real session with the mock board.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
async fn lyrics_follow_the_media_message_and_the_mock_board_accepts_them() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let mut mock = start_mock(tmp.path(), false, &["--token", "dev"]);
    let (port, tls_dir) = (mock.port, mock.tls_dir.clone());
    std::fs::copy(tls_dir.join("board.crt"), config_dir.join("board-cert.pem")).unwrap();

    let (_, pin) = load_cert(&config_dir)
        .unwrap()
        .expect("the pinned certificate");
    let creds = resolve(None, Some(pin), Some("dev".into())).unwrap();
    let web = Arc::new(FakeLrclib(Mutex::default()));
    let lyrics = Arc::new(Lyrics::new(
        &LyricsConfig {
            enabled: true,
            cache: None,
        },
        Box::new(Lrclib::new(web.clone())),
        Arc::new(SystemClock::new()),
    ));
    let player: Arc<dyn MediaProvider> = Arc::new(Player {
        since: Instant::now(),
    });
    let (signal, state, sent) = (
        CoverSignal::new(),
        MediaState::default(),
        MediaSent::default(),
    );
    let (p, s, st, se) = (player, signal.clone(), state, sent.clone());
    let feeds = FeedSet::new(vec![
        spec(move || {
            Box::new(MediaFeed::new(p.clone(), s.clone(), st.clone()).with_sent(se.clone()))
        }),
        spec(move || Box::new(LyricsFeed::new(lyrics.clone(), sent.clone(), true))),
    ]);
    let caps = feeds.capabilities();
    assert!(
        caps.contains(&"media") && caps.contains(&"media.lyrics"),
        "{caps:?}"
    );
    let h = hello(&Hello {
        token: "dev",
        version: env!("CARGO_PKG_VERSION"),
        os: "linux",
        computer: "test",
        capabilities: &caps,
        yield_: false,
    });
    let ws = link::connect("127.0.0.1", port, &creds).await.unwrap();
    let extras = Extras::new(None, Arc::new(CompanionHandler::new(signal)));
    let session = tokio::spawn(session::run(ws, h, "dev", feeds, extras));
    tokio::task::block_in_place(|| mock.drain(Duration::from_secs(6)));
    session.abort();

    let all = mock.lines.join("\n");
    assert!(capabilities(&mock).contains("media.lyrics"), "{all}");
    let first_media = mock
        .lines
        .iter()
        .position(|l| kind(l) == Some("media"))
        .unwrap_or_else(|| panic!("no media message:\n{all}"));
    let at = |text: &str| {
        mock.lines
            .iter()
            .position(|l| kind(l) == Some("lyrics") && l.contains(&format!("\"line\": \"{text}\"")))
    };
    let (first, second) = (at("first line"), at("second line"));
    assert!(first.is_some() && second.is_some(), "lines missing:\n{all}");
    assert!(
        first_media < first.unwrap() && first < second,
        "lyrics come after the media message, in order:\n{all}"
    );
    // only changes are sent, not one message per round
    let lyric_messages = mock
        .lines
        .iter()
        .filter(|l| kind(l) == Some("lyrics"))
        .count();
    assert!(
        lyric_messages <= 6,
        "{lyric_messages} lyrics messages:\n{all}"
    );
    // one lookup, asked as LRCLIB's `/api/get`
    let asked = web.0.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(
        asked[0].starts_with("https://lrclib.net/api/get?artist_name=Band&track_name=Song"),
        "{asked:?}"
    );
    assert!(
        !all.contains("PROTOCOL VIOLATION"),
        "the mock board found a problem:\n{all}"
    );
}
