//! Media: what is playing (and its cover), synced lyrics that follow it (`[media] lyrics = true`),
//! and the player's controls (`media` actions). Available wherever the OS has a media provider.
//!
//! The provider, what the media feed last sent (`MediaState`, for checking a seek; `MediaSent`,
//! for the lyrics), the lyrics' cache and backoff, and the handler's lane outlive a session.

use std::sync::Arc;
use std::time::Duration;

use bureau_core::actions::{ActionError, ActionKind, MediaAction, check_media, parse_media_id};
use bureau_core::config::Config;
use bureau_core::config::media::MediaSection;
use bureau_core::cover::CoverSignal;
use bureau_core::feed::{FeedSpec, Refresher, spec};
use bureau_core::throttle::WarnBudget;

use super::{Integration, Outside, Report};
use crate::dispatch::{Acting, ActionHandler};
use crate::lane::{ACTION_TIMEOUT, Lane};
use crate::lyrics::{Lrclib, Lyrics, LyricsConfig, LyricsFeed};
use crate::media::{MediaFeed, MediaProvider, MediaReads, MediaSent, MediaState};
use crate::web::Service;

/// The name its report carries (`bureau doctor` finds the report by it).
pub const NAME: &str = "Media";

pub struct MediaIntegration {
    provider: Arc<dyn MediaProvider>,
    reads: MediaReads,
    signal: CoverSignal,
    state: MediaState,
    /// What the media feed has sent the board, for the lyrics feed (the media feed clears it when
    /// a session begins).
    sent: MediaSent,
    /// None: lyrics are off, or there is no `media` here for them to follow.
    lyrics: Option<Arc<Lyrics>>,
    refresh: Refresher,
    handler: Arc<MediaHandler>,
}

impl MediaIntegration {
    /// On wherever the OS has a media provider, with whether synced lyrics follow it.
    pub fn report(cfg: &Config, outside: &Outside) -> Report {
        let mut notes = Vec::new();
        let section = cfg.media(&mut notes);
        Self::report_of(section, notes, outside)
    }

    /// What `[media]` (read once) and this OS make of it.
    fn report_of(section: MediaSection, notes: Vec<String>, outside: &Outside) -> Report {
        let Some(provider) = &outside.os.media else {
            return Report::unavailable(NAME, "not supported on this OS yet").with_warnings(notes);
        };
        let line = match (section.lyrics, follows(provider.as_ref())) {
            (true, true) => "synced lyrics from LRCLIB",
            (true, false) => "no lyrics: this OS's player doesn't say what is playing",
            (false, _) => "no lyrics ([media] lyrics = true in config.toml turns them on)",
        };
        Report::on(NAME, vec![line.into()]).with_warnings(notes)
    }

    /// Absent on an OS with no media provider. `signal` is the covers' signal strength (the
    /// board's `diag` sets it).
    pub fn open(cfg: &Config, outside: &Outside, signal: CoverSignal) -> (Report, Option<Self>) {
        let mut notes = Vec::new();
        let section = cfg.media(&mut notes);
        let mut report = Self::report_of(section, notes, outside);
        report.log_warnings();
        let Some(provider) = outside.os.media.clone().filter(|_| report.is_on()) else {
            return (report, None);
        };
        let wanted = section.lyrics && follows(provider.as_ref());
        let lyrics = wanted.then(|| lyrics(section, outside)).flatten();
        if wanted && lyrics.is_none() {
            report.lines =
                vec!["no lyrics: LRCLIB can't be reached from here (see the log)".into()];
        }
        let (state, refresh) = (MediaState::default(), Refresher::new());
        let integration = Some(Self {
            handler: Arc::new(MediaHandler::new(
                provider.clone(),
                state.clone(),
                refresh.clone(),
            )),
            reads: MediaReads::new(provider.clone()),
            provider,
            signal,
            state,
            sent: MediaSent::default(),
            lyrics,
            refresh,
        });
        (report, integration)
    }
}

/// Lyrics follow what the media feed has sent; without `media` there is nothing to follow.
fn follows(provider: &dyn MediaProvider) -> bool {
    provider.capabilities().contains(&"media")
}

/// Synced lyrics: `[media] lyrics = true`. None when it is off (no HTTPS client is built then,
/// and LRCLIB is never asked). The cache is `lyrics-cache.json` in the config folder.
fn lyrics(section: MediaSection, outside: &Outside) -> Option<Arc<Lyrics>> {
    let config = LyricsConfig::from_section(section, outside.dir);
    if !config.enabled {
        return None;
    }
    match outside.internet.web(Service::Lrclib) {
        Ok((web, clock)) => Some(Arc::new(Lyrics::new(
            &config,
            Box::new(Lrclib::new(web)),
            clock,
        ))),
        Err(why) => {
            tracing::warn!("lyrics are off: {why}");
            None
        }
    }
}

impl Integration for MediaIntegration {
    fn feeds(&self) -> Vec<(FeedSpec, Refresher)> {
        let (provider, signal, state) = (
            self.provider.clone(),
            self.signal.clone(),
            self.state.clone(),
        );
        let (sent, reads) = (self.sent.clone(), self.reads.clone());
        // The media feed makes the lyrics go again after the board forgot.
        let lyrics_refresh = Refresher::new();
        let after_media = lyrics_refresh.clone();
        let mut feeds = vec![(
            spec(move || {
                Box::new(
                    MediaFeed::new(provider.clone(), signal.clone(), state.clone())
                        .reading_through(reads.clone())
                        .with_sent(sent.clone())
                        .with_lyrics(after_media.clone()),
                )
            }),
            self.refresh.clone(),
        )];
        if let Some(lyrics) = &self.lyrics {
            let (lyrics, sent) = (lyrics.clone(), self.sent.clone());
            feeds.push((
                spec(move || Box::new(LyricsFeed::new(lyrics.clone(), sent.clone(), true))),
                lyrics_refresh,
            ));
        }
        feeds
    }

    fn handler(&self) -> Option<Arc<dyn ActionHandler>> {
        Some(self.handler.clone())
    }
}

/// `media` actions: `play_pause`, `next`, `prev`, `shuffle:<on|off>`, `repeat:<off|all|one>`,
/// `seek:<s>`, `volume:<%>` (a grammar, nothing else is used). A seek is checked against the last `media` message; one worker; the media feed
/// sends at once afterwards, even after a failure.
pub struct MediaHandler {
    provider: Arc<dyn MediaProvider>,
    state: MediaState,
    refresh: Refresher,
    lane: Lane,
    limit: Duration,
    warnings: WarnBudget,
}

impl MediaHandler {
    pub fn new(provider: Arc<dyn MediaProvider>, state: MediaState, refresh: Refresher) -> Self {
        Self {
            provider,
            state,
            refresh,
            lane: Lane::default(),
            limit: ACTION_TIMEOUT,
            warnings: WarnBudget::default(),
        }
    }

    async fn run(&self, id: &str) -> Result<(), ActionError> {
        let action = parse_media_id(id)?;
        check_media(action, &self.state.snapshot())?;
        let permit = self.lane.enter(&self.warnings)?;
        let provider = self.provider.clone();
        let result = permit
            .run(self.limit, move || match action {
                MediaAction::Control(c) => provider.control(c),
                MediaAction::Seek(to) => provider.seek(to),
                MediaAction::Volume(p) => provider.set_volume(p),
                MediaAction::Shuffle(on) => provider.set_shuffle(on),
                MediaAction::Repeat(r) => provider.set_repeat(r),
            })
            .await;
        self.refresh.refresh(); // the board should see the change now, not at the next heartbeat
        result
    }
}

impl ActionHandler for MediaHandler {
    fn kind(&self) -> ActionKind {
        ActionKind::Media
    }

    fn act<'a>(&'a self, id: &'a str) -> Acting<'a> {
        Box::pin(self.run(id))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{act, caps, every_key, silent};
    use super::super::{Internet, Os};
    use super::*;
    use crate::media::NowPlaying;
    use bureau_core::actions::MediaCommand;
    use bureau_core::config::parse;
    use serde_json::json;
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Mutex, mpsc};

    #[derive(Default)]
    struct Player {
        calls: Mutex<Vec<String>>,
        /// Says no `media` (a provider with nothing to offer).
        mute: bool,
    }
    impl MediaProvider for Player {
        fn capabilities(&self) -> Vec<&'static str> {
            if self.mute { vec![] } else { vec!["media"] }
        }
        fn now_playing(&self) -> NowPlaying {
            NowPlaying::default()
        }
        fn control(&self, c: MediaCommand) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("{c:?}"));
            Ok(())
        }
        fn seek(&self, s: u32) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("seek {s}"));
            Ok(())
        }
    }

    /// (the integration, the services whose doors were asked for)
    fn open(text: &str, player: Option<Player>) -> (Option<MediaIntegration>, Vec<Service>) {
        let cfg = parse(text).unwrap();
        let asked = Mutex::new(Vec::new());
        let outside = Outside {
            dir: Path::new("."),
            secret: &every_key,
            internet: Internet::offline().with_web(|s| {
                asked.lock().unwrap().push(s);
                silent()
            }),
            os: Os {
                media: player.map(|p| Arc::new(p) as Arc<dyn MediaProvider>),
                ..Os::none()
            },
        };
        let (report, got) = MediaIntegration::open(&cfg, &outside, CoverSignal::new());
        drop(outside);
        assert_eq!(report.is_on(), got.is_some(), "{report:?}");
        (got, asked.into_inner().unwrap())
    }

    const LYRICS: &str = "[media]\nlyrics = true\n";

    #[test]
    fn the_report_says_whether_there_is_a_player_and_lyrics() {
        let report = |text: &str, player: Option<Player>| {
            let outside = Outside {
                os: Os {
                    media: player.map(|p| Arc::new(p) as Arc<dyn MediaProvider>),
                    ..Os::none()
                },
                ..super::super::testing::outside(Path::new("."), &every_key, Internet::offline())
            };
            MediaIntegration::report(&parse(text).unwrap(), &outside)
        };
        assert_eq!(
            report(LYRICS, None),
            Report::unavailable("Media", "not supported on this OS yet")
        );
        let lines = |text, player| report(text, Some(player)).lines;
        assert_eq!(
            lines(LYRICS, Player::default()),
            ["synced lyrics from LRCLIB"]
        );
        assert_eq!(
            lines("", Player::default()),
            ["no lyrics ([media] lyrics = true in config.toml turns them on)"]
        );
        let mute = Player {
            mute: true,
            ..Player::default()
        };
        assert_eq!(
            lines(LYRICS, mute),
            ["no lyrics: this OS's player doesn't say what is playing"]
        );
    }

    #[test]
    fn a_media_section_that_is_wrong_is_in_the_report() {
        let outside =
            super::super::testing::outside(Path::new("."), &every_key, Internet::offline());
        let report =
            MediaIntegration::report(&parse("[media]\nlyrics = \"yes\"\n").unwrap(), &outside);
        assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
        assert!(report.warnings[0].contains("[media] lyrics"));
    }

    #[test]
    fn media_needs_a_provider_and_lyrics_need_the_setting_and_media() {
        assert!(open(LYRICS, None).0.is_none(), "no provider: nothing");
        let (plain, asked) = open("", Some(Player::default()));
        assert_eq!(caps(&plain.unwrap()), ["media", "media.art"]);
        assert!(asked.is_empty(), "no lyrics: LRCLIB's door is never made");
        let (with, asked) = open(LYRICS, Some(Player::default()));
        assert_eq!(caps(&with.unwrap()), ["media", "media.art", "media.lyrics"]);
        assert_eq!(asked, [Service::Lrclib], "only LRCLIB's door");
        let (mute, asked) = open(
            LYRICS,
            Some(Player {
                mute: true,
                ..Player::default()
            }),
        );
        assert!(
            !caps(&mute.unwrap()).contains(&"media.lyrics") && asked.is_empty(),
            "no media here: no lyrics either"
        );
    }

    #[test]
    fn lyrics_are_on_only_for_the_boolean_true_and_survive_no_client() {
        for off in [
            "[media]\n",
            "[media]\nlyrics = false\n",
            "[media]\nlyrics = \"yes\"\n",
        ] {
            let (m, asked) = open(off, Some(Player::default()));
            assert!(!caps(&m.unwrap()).contains(&"media.lyrics"), "{off:?}");
            assert!(asked.is_empty());
        }
        let cfg = parse(LYRICS).unwrap();
        let outside = Outside {
            dir: Path::new("."),
            secret: &every_key,
            internet: Internet::offline(),
            os: Os {
                media: Some(Arc::new(Player::default())),
                ..Os::none()
            },
        };
        let (report, m) = MediaIntegration::open(&cfg, &outside, CoverSignal::new());
        let m = m.unwrap();
        assert_eq!(
            report.lines,
            ["no lyrics: LRCLIB can't be reached from here (see the log)"]
        );
        assert_eq!(
            caps(&m),
            ["media", "media.art"],
            "no HTTPS client: no lyrics, no crash, media still there"
        );
    }

    /// A player that hangs, over several sessions' feeds: asked once, on one thread.
    #[test]
    fn every_session_asks_the_player_through_the_same_threads() {
        struct Hung(Arc<AtomicU32>, Mutex<mpsc::Receiver<()>>);
        impl MediaProvider for Hung {
            fn capabilities(&self) -> Vec<&'static str> {
                vec!["media"]
            }
            fn now_playing(&self) -> NowPlaying {
                self.0.fetch_add(1, Ordering::SeqCst);
                let _ = self.1.lock().map(|r| r.recv());
                NowPlaying::default()
            }
            fn control(&self, _: MediaCommand) -> Result<(), ActionError> {
                Ok(())
            }
        }
        let (asked, (release, hung)) = (Arc::new(AtomicU32::new(0)), mpsc::channel());
        let player: Arc<dyn MediaProvider> = Arc::new(Hung(asked.clone(), Mutex::new(hung)));
        let cfg = parse("").unwrap();
        let outside = Outside {
            os: Os {
                media: Some(player),
                ..Os::none()
            },
            ..super::super::testing::outside(Path::new("."), &every_key, Internet::offline())
        };
        let m = MediaIntegration::open(&cfg, &outside, CoverSignal::new());
        let m = m.1.unwrap();
        let sessions: Vec<_> = (0..3)
            .map(|_| {
                let mut feed = (m.feeds()[0].0)();
                std::thread::spawn(move || {
                    feed.round(&bureau_core::feed::Round::default())
                        .map(|r| r.message)
                        .map(|_| ())
                })
            })
            .collect();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        drop(release);
        for s in sessions {
            s.join().unwrap().unwrap();
        }
    }

    fn handler(player: Arc<Player>, state: MediaState) -> MediaHandler {
        MediaHandler::new(player, state, Refresher::new())
    }

    #[tokio::test]
    async fn controls_reach_the_player() {
        let player = Arc::new(Player::default());
        let h = handler(player.clone(), MediaState::default());
        assert_eq!(act(&h, "next").await, Ok(()));
        assert_eq!(*player.calls.lock().unwrap(), ["Next"]);
    }

    #[tokio::test]
    async fn a_seek_is_checked_against_the_last_media_message() {
        let player = Arc::new(Player::default());
        let state = MediaState::default();
        let h = handler(player.clone(), state.clone());
        assert_eq!(
            act(&h, "seek:30").await,
            Err(ActionError::new("not supported"))
        );
        state.set_for_test(json!({"duration_s": 100, "can_seek": true}));
        assert_eq!(
            act(&h, "seek:101").await,
            Err(ActionError::new("out of range"))
        );
        assert_eq!(act(&h, "seek:30").await, Ok(()));
        assert_eq!(*player.calls.lock().unwrap(), ["seek 30"]);
    }
}
