//! The board stalls and forgets (PROTOCOL.md `forgot`): in one session, over the mock board
//! (`bureau-mock-board`), after a 6 s gap every feed's data is on the board again, the cover
//! too, and the internet source was not asked again for it.

use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bureau_core::cover::CoverSignal;
use bureau_core::feed::{FeedSet, Refresher, spec};
use bureau_core::protocol::{Hello, hello};
use bureau_core::session::{self, Extras, IgnoreBoard};
use bureau_mock_board::{Board, Options, serve};
use bureau_providers::display::{Display, DisplayFeed};
use bureau_providers::media::{MediaFeed, MediaProvider, MediaState, NowPlaying};
use bureau_providers::uptime::{Outcome, Probe, Site, State, Uptime, UptimeFeed};
use bureau_providers::{Cpu, Stats, StatsFeed, StatsProvider, StatsSource};
use tokio::net::TcpListener;

struct Player(Vec<u8>);
impl MediaProvider for Player {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["media"]
    }
    fn now_playing(&self) -> NowPlaying {
        NowPlaying {
            playing: true,
            title: Some("Song".into()),
            artist: Some("Band".into()),
            ..NowPlaying::default()
        }
    }
    fn control(
        &self,
        _c: bureau_core::actions::MediaCommand,
    ) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
    fn artwork(&self) -> Option<Vec<u8>> {
        Some(self.0.clone())
    }
}

struct Cpu1;
impl StatsProvider for Cpu1 {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.cpu"]
    }
    fn read(&mut self) -> Stats {
        Stats {
            cpu: Some(Cpu {
                load: Some(1.0),
                temp: None,
            }),
            ..Stats::default()
        }
    }
}

struct On;
impl Display for On {
    fn on(&self) -> Option<bool> {
        Some(true)
    }
}

/// Counts the rounds of checks (each is a call to the internet).
struct Rounds(Arc<AtomicU32>);
impl Probe for Rounds {
    fn probe_all(&self, urls: &[String], _timeout: Duration) -> Vec<Outcome> {
        self.0.fetch_add(1, SeqCst);
        urls.iter()
            .map(|_| Outcome {
                state: State::Up,
                ms: 12,
            })
            .collect()
    }
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..1500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_six_second_gap_in_one_session_and_everything_is_on_the_board_again() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(80, 80, image::Rgb([29, 185, 84]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let player: Arc<dyn MediaProvider> = Arc::new(Player(png.into_inner()));
    let rounds = Arc::new(AtomicU32::new(0));
    let uptime = Arc::new(Uptime::new(
        vec![Site {
            name: "Site".into(),
            url: "https://site.example".into(),
        }],
        Arc::new(Rounds(rounds.clone())),
    ));
    let feeds = FeedSet::new(vec![
        spec(|| {
            Box::new(StatsFeed::new(vec![StatsSource {
                name: "t",
                provider: Box::new(Cpu1),
            }]))
        }),
        spec(move || {
            Box::new(MediaFeed::new(
                player.clone(),
                CoverSignal::new(),
                MediaState::default(),
            ))
        }),
        spec(|| Box::new(DisplayFeed::new(Arc::new(On)))),
        spec(move || Box::new(UptimeFeed::new(uptime.clone()))),
    ]);
    let caps = feeds.capabilities();

    let board = Board::new(Options {
        quiet: true,
        ..Options::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(serve(board.clone(), listener, None));
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws"))
        .await
        .unwrap();
    let hello = hello(&Hello {
        token: "dev",
        version: "0",
        os: "test",
        computer: "PC",
        capabilities: &caps,
        yield_: false,
    });
    let companion = tokio::spawn(session::run(
        ws,
        hello,
        "dev",
        feeds,
        Extras::new(None, Arc::new(IgnoreBoard)),
    ));

    let kinds = ["stats", "media", "display", "uptime"];
    let has_all = |board: &Board| {
        let shown = board.shown();
        kinds.iter().all(|k| shown.contains_key(*k)) && board.cover_shown()
    };
    until("the first data", || has_all(&board)).await;
    let rounds_before = rounds.load(SeqCst);
    assert_eq!(rounds_before, 1);
    assert_eq!(board.forgots(), 0);
    let seen_before = Arc::new(Mutex::new(0usize));
    *seen_before.lock().unwrap() = board.state().received.len();

    // The board's Wi-Fi hangs for 6 s: past its 5 s it drops what it was told. The messages the
    // companion sends meanwhile wait; the first to be read after is answered with `forgot`.
    board.stall(Duration::from_secs(6));
    until("the board dropping its data", || {
        board.shown().is_empty() && !board.cover_shown()
    })
    .await;
    until("the board saying forgot and having it all again", || {
        board.forgots() == 1 && has_all(&board)
    })
    .await;
    assert!(!companion.is_finished(), "the same session carried on");
    assert_eq!(
        rounds.load(SeqCst),
        rounds_before,
        "the sites were not asked again for it"
    );
    assert!(board.problems().is_empty(), "{:?}", board.problems());
    companion.abort();
}

/// A player that takes a moment to say what it plays (paused, so the line never changes).
struct SlowPlayer;
impl MediaProvider for SlowPlayer {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["media"]
    }
    fn now_playing(&self) -> NowPlaying {
        std::thread::sleep(Duration::from_millis(300));
        NowPlaying {
            playing: false,
            title: Some("Song".into()),
            artist: Some("Band".into()),
            position_s: Some(2),
            duration_s: Some(120),
            ..NowPlaying::default()
        }
    }
    fn control(
        &self,
        _c: bureau_core::actions::MediaCommand,
    ) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
}

/// LRCLIB, which has one line for every track.
struct OneLine;
impl bureau_providers::web::WebGet for OneLine {
    fn get(
        &self,
        _url: &str,
        _headers: &[(&str, &str)],
        _max_bytes: usize,
        _timeout: Duration,
    ) -> Result<Vec<u8>, bureau_providers::web::WebError> {
        Ok(br#"[{"duration": 120, "syncedLyrics": "[00:01.00]la la"}]"#.to_vec())
    }
}

/// The board drops its lyrics when a `media` message names a track it doesn't have, as every one
/// does after it forgot. So they go again after that `media`, even when the line is the same and
/// the lyrics feed answered the `forgot` first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_lyrics_come_again_after_their_track() {
    use bureau_core::feed::Outgoing;
    use bureau_core::protocol::Welcome;
    use bureau_providers::lyrics::{Lrclib, Lyrics, LyricsConfig, LyricsFeed};
    use bureau_providers::media::MediaSent;
    use bureau_providers::web::SystemClock;

    let lyrics = Arc::new(Lyrics::new(
        &LyricsConfig {
            enabled: true,
            cache: None,
        },
        Box::new(Lrclib::new(Arc::new(OneLine))),
        Arc::new(SystemClock::new()),
    ));
    let sent = MediaSent::default();
    let refresh = Refresher::new();
    let (to_media, after_media) = (sent.clone(), refresh.clone());
    let player: Arc<dyn MediaProvider> = Arc::new(SlowPlayer);
    let (forgot, _) = tokio::sync::watch::channel(0u32);
    let set = FeedSet::with_refreshers(vec![
        (
            spec(move || {
                Box::new(
                    MediaFeed::new(player.clone(), CoverSignal::new(), MediaState::default())
                        .with_sent(to_media.clone())
                        .with_lyrics(after_media.clone()),
                )
            }),
            Refresher::new(),
        ),
        (
            spec(move || Box::new(LyricsFeed::new(lyrics.clone(), sent.clone(), true))),
            refresh,
        ),
    ])
    .forgetting(forgot.clone());
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let task = tokio::spawn(set.run(
        Welcome {
            firmware: None,
            art_max: None,
            screen_on: true,
            trial: None,
        },
        tx,
        |_, _| {},
    ));
    // What the board shows, by its own rule: a `media` for a track it doesn't have drops the line.
    let mut track = false;
    let mut line = String::new();
    for round in 0..4 {
        if round > 0 {
            (track, line) = (false, String::new());
            forgot.send_modify(|n| *n += 1);
        }
        tokio::time::timeout(Duration::from_secs(10), async {
            while !(track && line == "la la") {
                let Outgoing::Json(m) = rx.recv().await.unwrap() else {
                    continue;
                };
                match m.kind.as_str() {
                    "media" if !track => (track, line) = (true, String::new()),
                    "lyrics" => line = m.data["line"].as_str().unwrap().to_owned(),
                    _ => {}
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("round {round}: no lyrics after their track"));
    }
    drop(rx);
    let _ = task.await;
}

/// Counts every request and answers: the STM trip updates (one bus, due in 5 minutes), and a
/// failure for everything else (GitHub down: its parts are asked again whenever they may be).
struct CountingWeb {
    stm: AtomicU32,
    github: AtomicU32,
}

impl bureau_providers::web::WebGet for CountingWeb {
    fn get(
        &self,
        url: &str,
        _headers: &[(&str, &str)],
        _max_bytes: usize,
        _timeout: Duration,
    ) -> Result<Vec<u8>, bureau_providers::web::WebError> {
        use bureau_providers::gtfs::*;
        use prost::Message;
        if url.contains("github") {
            self.github.fetch_add(1, SeqCst);
            return Err(bureau_providers::web::WebError::Status(500));
        }
        self.stm.fetch_add(1, SeqCst);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let event = Some(StopTimeEvent {
            time: Some(now as i64 + 300),
        });
        Ok(FeedMessage {
            header: Some(FeedHeader {
                timestamp: Some(now),
            }),
            entity: vec![FeedEntity {
                id: Some("1".into()),
                trip_update: Some(TripUpdate {
                    trip: Some(TripDescriptor {
                        route_id: Some("24".into()),
                    }),
                    stop_time_update: vec![StopTimeUpdate {
                        arrival: None,
                        departure: event,
                        stop_id: Some("52552".into()),
                    }],
                }),
            }],
        }
        .encode_to_vec())
    }
}

/// Every time the board forgets, the feeds that read the internet answer from memory: the STM
/// trip updates and GitHub are not requested again, however many times it happens.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_board_forgetting_again_and_again_costs_the_internet_nothing() {
    use bureau_core::config::transit::AppStop;
    use bureau_core::feed::Outgoing;
    use bureau_core::protocol::Welcome;
    use bureau_core::secrets::Token;
    use bureau_providers::github::{Github, GithubConfig, GithubFeed};
    use bureau_providers::stm::{StmConfig, StmTransit};
    use bureau_providers::transit::TransitFeed;
    use bureau_providers::web::SystemClock;

    let web = Arc::new(CountingWeb {
        stm: AtomicU32::new(0),
        github: AtomicU32::new(0),
    });
    let clock = Arc::new(SystemClock::new());
    let stm = Arc::new(StmTransit::new(
        StmConfig {
            api_key: Token::new("key"),
            metro: false,
            stops: vec![AppStop::new("52552", "24", "Home")],
        },
        web.clone(),
        clock.clone(),
    ));
    let github = Arc::new(Github::new(
        GithubConfig {
            token: Token::new("token"),
            repos: vec!["o/r".into()],
            ..GithubConfig::default()
        },
        web.clone(),
        clock,
    ));
    let (forgot, _) = tokio::sync::watch::channel(0u32);
    let set = FeedSet::new(vec![
        spec(move || Box::new(TransitFeed::new(stm.clone()))),
        spec(move || Box::new(GithubFeed::new(github.clone()))),
    ])
    .forgetting(forgot.clone());
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let task = tokio::spawn(set.run(
        Welcome {
            firmware: None,
            art_max: None,
            screen_on: true,
            trial: None,
        },
        tx,
        |_, _| {},
    ));
    let mut kinds = Vec::new();
    for _ in 0..2 {
        let Outgoing::Json(m) = rx.recv().await.unwrap() else {
            panic!("a message")
        };
        kinds.push(m.kind);
    }
    kinds.sort();
    assert_eq!(kinds, ["github", "transit"]);
    let (stm_before, github_before) = (web.stm.load(SeqCst), web.github.load(SeqCst));
    assert!(stm_before >= 1 && github_before >= 1, "they did ask once");

    for _ in 0..3 {
        forgot.send_modify(|n| *n += 1);
        let mut again = Vec::new();
        for _ in 0..2 {
            let Outgoing::Json(m) = rx.recv().await.unwrap() else {
                panic!("a message")
            };
            again.push(m.kind);
        }
        again.sort();
        assert_eq!(again, ["github", "transit"], "both said again");
    }
    assert_eq!(web.stm.load(SeqCst), stm_before, "no trip updates again");
    assert_eq!(
        web.github.load(SeqCst),
        github_before,
        "no GitHub request again"
    );
    drop(rx);
    let _ = task.await;
}
