//! Now playing: what a media provider reports, the feed that sends it, and the cover after it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bureau_core::actions::{ActionError, MediaCommand};
use bureau_core::art;
use bureau_core::cover::{Cover, CoverSignal};
use bureau_core::feed::{Feed, Outgoing, Payload, Policy};
use bureau_core::poller::Poller;
use bureau_core::protocol::Welcome;
use bureau_core::text::clip_utf8;
use serde_json::Value;

pub const MEDIA_TIMEOUT: Duration = Duration::from_secs(6);
pub const ART_TIMEOUT: Duration = Duration::from_secs(12);

/// The board's `HUB_MEDIA_TEXT_LEN` is 160 (with the terminator): longer text is cut here, and a
/// web page can set a 4,096-unit title, which would push the message past its 16 KiB frame.
pub const TITLE_MAX_BYTES: usize = 159;
pub const APP_MAX_BYTES: usize = 64;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NowPlaying {
    pub playing: bool,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub app: Option<String>,
    pub position_s: Option<i64>,
    pub duration_s: Option<i64>,
    /// For the lyrics lookup only (M4): never sent in `media`.
    pub album: Option<String>,
    /// Only set where the provider really can (PROTOCOL.md `media`); None: not sent.
    pub can_seek: Option<bool>,
    pub can_volume: Option<bool>,
    pub volume: Option<i64>,
}

impl NowPlaying {
    /// base.py `NowPlaying.to_payload`.
    pub fn to_payload(&self) -> Payload {
        // The computer's volume is known with or without a track.
        let mut sound = Payload::new();
        if let (Some(volume), Some(true)) = (self.volume, self.can_volume) {
            sound.insert("can_volume".into(), true.into());
            sound.insert("volume".into(), volume.clamp(0, 100).into());
        }
        let mut out = Payload::new();
        if !self.playing && self.title.as_deref().is_none_or(str::is_empty) {
            out.insert("playing".into(), false.into());
            out.extend(sound);
            return out;
        }
        out.insert("playing".into(), self.playing.into());
        for (key, value, max) in [
            ("title", &self.title, TITLE_MAX_BYTES),
            ("artist", &self.artist, TITLE_MAX_BYTES),
            ("app", &self.app, APP_MAX_BYTES),
        ] {
            if let Some(v) = value {
                out.insert(key.into(), clip_utf8(v, max).into());
            }
        }
        for (key, value) in [
            ("position_s", self.position_s),
            ("duration_s", self.duration_s),
        ] {
            if let Some(v) = value {
                out.insert(key.into(), v.into());
            }
        }
        if self.can_seek == Some(true) && self.duration_s.is_some_and(|d| d != 0) {
            out.insert("can_seek".into(), true.into());
        }
        out.extend(sound);
        out
    }

    /// From the recorded golden inputs (and handy in tests).
    pub fn from_json(v: &Value) -> Self {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(String::from);
        let n = |k: &str| v.get(k).and_then(Value::as_i64);
        let b = |k: &str| v.get(k).and_then(Value::as_bool);
        Self {
            playing: b("playing").unwrap_or(false),
            title: s("title"),
            artist: s("artist"),
            app: s("app"),
            position_s: n("position_s"),
            duration_s: n("duration_s"),
            album: s("album"),
            can_seek: b("can_seek"),
            can_volume: b("can_volume"),
            volume: n("volume"),
        }
    }
}

/// `Spotify.exe` -> `Spotify`; `Pkg!App` -> `Pkg` (the AppUserModelId's first part).
pub fn app_name(aumid: &str) -> Option<String> {
    let first = aumid.split('!').next().unwrap_or("");
    let name = first.strip_suffix(".exe").unwrap_or(first);
    (!name.is_empty()).then(|| name.to_string())
}

/// Methods take `&self` and block: the feed calls them on poller threads, the dispatcher on a
/// worker thread, each with its own time limit.
pub trait MediaProvider: Send + Sync + 'static {
    /// `["media"]` when this machine can read what is playing, else empty.
    fn capabilities(&self) -> Vec<&'static str>;
    fn now_playing(&self) -> NowPlaying;
    fn control(&self, command: MediaCommand) -> Result<(), ActionError>;
    /// Move the current track to `seconds` (already checked against its duration).
    fn seek(&self, _seconds: u32) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
    /// Set the system output volume, 0-100.
    fn set_volume(&self, _percent: u32) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
    /// The current track's cover as an image file (JPEG, PNG...), if the OS offers one.
    fn artwork(&self) -> Option<Vec<u8>> {
        None
    }
}

/// The last `media` payload read, for the action checks (a seek only within the duration, and
/// only where the player said it can).
#[derive(Clone, Default)]
pub struct MediaState(Arc<Mutex<Payload>>);

impl MediaState {
    pub fn snapshot(&self) -> Payload {
        self.0.lock().map(|g| g.clone()).unwrap_or_default()
    }
    fn set(&self, payload: &Payload) {
        if let Ok(mut g) = self.0.lock() {
            *g = payload.clone();
        }
    }

    /// For tests of what depends on the last media message.
    pub fn set_for_test(&self, v: serde_json::Value) {
        if let Some(map) = v.as_object() {
            self.set(map);
        }
    }
}

/// Now playing, sent when it changes, with the track's cover after it (feeds.py `MediaFeed`).
pub struct MediaFeed {
    caps: Vec<&'static str>,
    now: Poller<NowPlaying>,
    art: Poller<Option<Vec<u8>>>,
    cover: Cover,
    state: MediaState,
    frame: Option<Vec<u8>>,
    art_timeout: Duration,
}

impl MediaFeed {
    pub fn new(provider: Arc<dyn MediaProvider>, signal: CoverSignal, state: MediaState) -> Self {
        let mut caps = provider.capabilities();
        if caps.contains(&"media") {
            caps.push("media.art"); // the image decoder is built in: art is always possible
        }
        let (p1, p2) = (provider.clone(), provider);
        Self {
            caps,
            now: Poller::new("media", move || p1.now_playing()),
            art: Poller::new("media cover", move || p2.artwork()),
            cover: Cover::new(signal),
            state,
            frame: None,
            art_timeout: ART_TIMEOUT,
        }
    }

    #[cfg(test)]
    fn with_art_timeout(mut self, limit: Duration) -> Self {
        self.art_timeout = limit;
        self
    }
}

impl Feed for MediaFeed {
    fn name(&self) -> &'static str {
        "media"
    }
    fn policy(&self) -> Policy {
        // read() may wait for the player (6 s) and for its cover (12 s): the runner's limit is above that.
        Policy {
            timeout: Duration::from_secs(25),
            ..Policy::new(Duration::from_secs(1))
        }
    }
    fn capabilities(&self) -> Vec<&'static str> {
        self.caps.clone()
    }
    fn begin(&mut self, welcome: &Welcome) {
        self.frame = None;
        self.cover.begin(welcome.art_max);
    }
    fn read(&mut self) -> Result<Option<Payload>, String> {
        let np = self.now.poll(MEDIA_TIMEOUT)?;
        // `position_s: 0` is sent (Python leaves a zero position out): a deliberate change, the
        // board shows 0:00 for a track that has just begun instead of an unknown position.
        let mut payload = np.to_payload();
        self.state.set(&payload);
        let (art, art_timeout) = (&mut self.art, self.art_timeout);
        self.frame = self.cover.frame(
            np.title.as_deref(),
            np.artist.as_deref(),
            Instant::now(),
            || {
                // `poll_fresh`: a cover that came in late for the previous track is not this one's.
                art.poll_fresh(art_timeout)
                    .ok()
                    .flatten()
                    .filter(|b| b.len() <= art::MAX_COVER_BYTES)
            },
        );
        if let Some(accent) = &self.cover.accent
            && np.title.as_deref().is_some_and(|t| !t.is_empty())
        {
            payload.insert("accent".into(), accent.clone().into());
        }
        Ok(Some(payload))
    }
    fn after(&mut self) -> Vec<Outgoing> {
        self.frame
            .take()
            .map(Outgoing::Binary)
            .into_iter()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    #[test]
    fn the_app_name_comes_from_the_aumid() {
        assert_eq!(app_name("Spotify.exe").as_deref(), Some("Spotify"));
        assert_eq!(
            app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic").as_deref(),
            Some("Microsoft.ZuneMusic_8wekyb3d8bbwe")
        );
        assert_eq!(app_name(""), None);
    }

    struct Fake {
        now: Mutex<NowPlaying>,
        art: Option<Vec<u8>>,
    }
    impl MediaProvider for Fake {
        fn capabilities(&self) -> Vec<&'static str> {
            vec!["media"]
        }
        fn now_playing(&self) -> NowPlaying {
            self.now.lock().unwrap().clone()
        }
        fn control(&self, _c: MediaCommand) -> Result<(), ActionError> {
            Ok(())
        }
        fn artwork(&self) -> Option<Vec<u8>> {
            self.art.clone()
        }
    }

    fn png() -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(64, 64, image::Rgb([29, 185, 84]))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn feed(now: NowPlaying, art: Option<Vec<u8>>) -> (MediaFeed, Arc<Fake>) {
        let fake = Arc::new(Fake {
            now: Mutex::new(now),
            art,
        });
        (
            MediaFeed::new(fake.clone(), CoverSignal::new(), MediaState::default()),
            fake,
        )
    }

    fn playing(title: &str) -> NowPlaying {
        NowPlaying {
            playing: true,
            title: Some(title.into()),
            artist: Some("Band".into()),
            ..NowPlaying::default()
        }
    }

    #[test]
    fn the_feed_advertises_media_and_art() {
        let (f, _) = feed(NowPlaying::default(), None);
        assert_eq!(f.capabilities(), vec!["media", "media.art"]);
    }

    #[test]
    fn a_new_track_sends_media_with_its_accent_then_the_cover_frame() {
        let (mut f, _) = feed(playing("Song"), Some(png()));
        f.begin(&Welcome {
            firmware: None,
            art_max: Some(352),
        });
        let payload = f.read().unwrap().unwrap();
        assert_eq!(payload["title"], json!("Song"));
        assert_eq!(payload["accent"], json!("#1EBF57"));
        let frames = f.after();
        assert_eq!(frames.len(), 1);
        let Outgoing::Binary(bytes) = &frames[0] else {
            panic!()
        };
        assert!(bytes.starts_with(b"BA") && bytes.len() == 8 + 352 * 352 * 2);
        // the same track again: the message is unchanged (the runner skips it), no new frame
        let again = f.read().unwrap().unwrap();
        assert_eq!(again, payload);
        assert!(f.after().is_empty());
    }

    #[test]
    fn nothing_playing_sends_playing_false_and_a_blank_cover_once() {
        let (mut f, _) = feed(NowPlaying::default(), None);
        f.begin(&Welcome {
            firmware: None,
            art_max: None,
        });
        let payload = f.read().unwrap().unwrap();
        assert_eq!(Value::Object(payload), json!({"playing": false}));
        assert_eq!(f.after().len(), 1, "the blank cover");
        f.read().unwrap();
        assert!(f.after().is_empty());
    }

    #[test]
    fn a_late_cover_is_not_shown_for_the_next_track() {
        // The first cover read (track A, green) takes longer than the limit; the track then
        // changes to B and the second read gives a blue cover.
        struct Slow {
            now: Mutex<NowPlaying>,
            reads: std::sync::atomic::AtomicU32,
            green: Vec<u8>,
            blue: Vec<u8>,
        }
        impl MediaProvider for Slow {
            fn capabilities(&self) -> Vec<&'static str> {
                vec!["media"]
            }
            fn now_playing(&self) -> NowPlaying {
                self.now.lock().unwrap().clone()
            }
            fn control(&self, _c: MediaCommand) -> Result<(), ActionError> {
                Ok(())
            }
            fn artwork(&self) -> Option<Vec<u8>> {
                if self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    std::thread::sleep(Duration::from_millis(300));
                    Some(self.green.clone())
                } else {
                    Some(self.blue.clone())
                }
            }
        }
        let colour = |c: [u8; 3]| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_pixel(64, 64, image::Rgb(c))
                .write_to(&mut out, image::ImageFormat::Png)
                .unwrap();
            out.into_inner()
        };
        let slow = Arc::new(Slow {
            now: Mutex::new(playing("A")),
            reads: Default::default(),
            green: colour([29, 185, 84]),
            blue: colour([30, 60, 220]),
        });
        let mut f = MediaFeed::new(slow.clone(), CoverSignal::new(), MediaState::default())
            .with_art_timeout(Duration::from_millis(50));
        let a = f.read().unwrap().unwrap();
        assert_eq!(a.get("accent"), None, "A's cover did not arrive in time");
        std::thread::sleep(Duration::from_millis(450)); // A's cover is now sitting there, late
        *slow.now.lock().unwrap() = playing("B");
        let b = f.read().unwrap().unwrap();
        assert_eq!(b["title"], json!("B"));
        let accent = b["accent"].as_str().expect("B's own cover").to_string();
        assert_ne!(accent, "#1EBF57", "A's green is not B's accent");
        assert!(accent.starts_with('#'));
    }

    #[test]
    fn long_text_is_cut_to_what_the_board_takes() {
        let np = NowPlaying {
            playing: true,
            title: Some("é".repeat(10_000)),
            artist: Some("a".repeat(20 * 1024)),
            app: Some("b".repeat(500)),
            ..NowPlaying::default()
        };
        let p = np.to_payload();
        let len = |k: &str| p[k].as_str().unwrap().len();
        assert_eq!((len("title"), len("artist"), len("app")), (158, 159, 64));
        assert!(Value::Object(p).to_string().len() < 1024);
    }

    #[test]
    fn the_last_payload_is_shared_for_the_actions_checks() {
        let state = MediaState::default();
        let fake = Arc::new(Fake {
            now: Mutex::new(NowPlaying {
                duration_s: Some(200),
                can_seek: Some(true),
                ..playing("S")
            }),
            art: None,
        });
        let mut f = MediaFeed::new(fake, CoverSignal::new(), state.clone());
        f.read().unwrap();
        let seen = state.snapshot();
        assert_eq!(
            (seen.get("duration_s"), seen.get("can_seek")),
            (Some(&json!(200)), Some(&json!(true)))
        );
    }
}
