//! Now playing: what a media provider reports, the feed that sends it, and the cover after it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bureau_core::actions::{ActionError, MediaCommand, Repeat};
use bureau_core::art;
use bureau_core::board_slots;
use bureau_core::cover::{Cover, CoverSignal};
use bureau_core::feed::{Again, Feed, Outgoing, Payload, Policy, Reading, Refresher, Round};
use bureau_core::poller::Poller;
use bureau_core::protocol::Welcome;
use bureau_core::text::printable;
use serde_json::Value;

pub const MEDIA_TIMEOUT: Duration = Duration::from_secs(6);
pub const ART_TIMEOUT: Duration = Duration::from_secs(12);

// What the board needs from `media`, and the cadences that follow (PROTOCOL.md `media`,
// firmware ui_model.c):
//
// - The board advances a playing track's position by one every second on its own
//   (`ui_model_tick`: "The companion only sends `media` when something changes"). So a message is
//   needed when the track, the play state, the volume or the cover changes, or when the position
//   stops following the board's own count (a seek, a stall): not once a second.
// - The board treats the computer as offline after 5 s without any message
//   (`hub_session.c` ONLINE_TIMEOUT_MS); the `stats` heartbeat every second covers that, so
//   `media` needs no keepalive of its own.
/// How often the player is asked while a track plays: a pause, a skip or a seek made in the player
/// itself is on the board within this, and the board's counter covers the seconds between. (A
/// seek or volume change made on the board refreshes the feed at once.)
pub const PLAYING_POLL: Duration = Duration::from_secs(2);
/// How often the player is asked while nothing plays: a track that starts shows on the board
/// within this. Nothing on the board moves meanwhile.
pub const IDLE_POLL: Duration = Duration::from_secs(3);
/// A position within this many seconds of the board's own count is not sent: the player is
/// read once per `PLAYING_POLL` and reports whole seconds, so a reading is up to a second off
/// the board's count without anything being wrong.
pub const POSITION_SLACK_S: i64 = 2;
/// A playing track's position is sent at least this often, so the board's count (its timer and
/// the computer's clock never agree exactly) is pulled back within a few seconds of the player.
pub const POSITION_RESYNC: Duration = Duration::from_secs(30);

/// Title and artist are cut to what the board keeps (`board_slots::MEDIA_TEXT`): a web page can
/// set a 4,096-unit title, which would push the message past its 16 KiB frame.
pub const APP_MAX_BYTES: usize = 64;
/// The album is only used to match lyrics: a longer one is cut (and cleaned of control characters)
/// before it is kept or put in a lookup address.
pub const MAX_ALBUM_BYTES: usize = 200;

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
    /// Only set where the player lets it be changed (a web page or a radio doesn't).
    pub shuffle: Option<bool>,
    pub repeat: Option<Repeat>,
}

impl NowPlaying {
    /// The `media` message's data.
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
            ("title", &self.title, board_slots::MEDIA_TEXT),
            ("artist", &self.artist, board_slots::MEDIA_TEXT),
            ("app", &self.app, APP_MAX_BYTES),
        ] {
            if let Some(v) = value {
                out.insert(key.into(), board_slots::fit(v, max).into());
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
        if let Some(shuffle) = self.shuffle {
            out.insert("shuffle".into(), shuffle.into());
        }
        if let Some(repeat) = self.repeat {
            out.insert("repeat".into(), repeat.as_str().into());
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
            shuffle: b("shuffle"),
            repeat: match v.get("repeat").and_then(Value::as_str) {
                Some("off") => Some(Repeat::Off),
                Some("all") => Some(Repeat::All),
                Some("one") => Some(Repeat::One),
                _ => None,
            },
        }
    }
}

#[cfg(test)]
mod mode_tests {
    use super::*;

    #[test]
    fn shuffle_and_repeat_are_sent_only_with_a_track_whose_player_has_them() {
        let mut np = NowPlaying {
            playing: true,
            title: Some("T".into()),
            ..NowPlaying::default()
        };
        assert!(!np.to_payload().contains_key("shuffle"));
        np.shuffle = Some(false);
        np.repeat = Some(Repeat::One);
        assert_eq!(np.to_payload()["shuffle"], false);
        assert_eq!(np.to_payload()["repeat"], "one");
        np.playing = false;
        np.title = None;
        assert!(!np.to_payload().contains_key("repeat"), "no track");
    }
}

/// `Spotify.exe` -> `Spotify`; `Pkg!App` -> `Pkg` (the AppUserModelId's first part).
pub fn app_name(aumid: &str) -> Option<String> {
    let first = aumid.split('!').next().unwrap_or("");
    let name = first.strip_suffix(".exe").unwrap_or(first);
    (!name.is_empty()).then(|| name.to_string())
}

/// Methods take `&self` and block: the feed calls them on poller threads, the media action handler on a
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
    fn set_shuffle(&self, _on: bool) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
    fn set_repeat(&self, _repeat: Repeat) -> Result<(), ActionError> {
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

/// What the board was last given about the track, as the lyrics feed needs it:
/// the position was true at `at`.
#[derive(Debug, Clone, PartialEq)]
pub struct SentMedia {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_s: i64,
    pub position_s: i64,
    pub playing: bool,
    /// When the player was read.
    pub at: Instant,
}

/// Shared between the media feed (which writes it) and the lyrics feed (which reads it). Only
/// what was read *and* sent counts: a new track's lines must not reach the board before its
/// `media` message does (the board drops lyrics on a new track). None: nothing sent yet this
/// session.
#[derive(Clone, Default)]
pub struct MediaSent(Arc<Mutex<Option<SentMedia>>>);

impl MediaSent {
    pub fn get(&self) -> Option<SentMedia> {
        self.0.lock().ok().and_then(|g| g.clone())
    }
    pub fn set(&self, sent: Option<SentMedia>) {
        if let Ok(mut g) = self.0.lock() {
            *g = sent;
        }
    }
}

/// The two threads that ask the player (what is playing, its cover). Each session has a
/// `MediaFeed` of its own over the same reads, so a player that hangs holds these two, however
/// often the board reconnects.
#[derive(Clone)]
pub struct MediaReads {
    now: Arc<Mutex<Poller<NowPlaying>>>,
    art: Arc<Mutex<Poller<Option<Vec<u8>>>>>,
}

impl MediaReads {
    pub fn new(provider: Arc<dyn MediaProvider>) -> Self {
        let (p1, p2) = (provider.clone(), provider);
        Self {
            now: Arc::new(Mutex::new(Poller::new("media", move || p1.now_playing()))),
            art: Arc::new(Mutex::new(Poller::new("media cover", move || p2.artwork()))),
        }
    }
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Now playing, sent when it changes, with the track's cover after it.
pub struct MediaFeed {
    caps: Vec<&'static str>,
    reads: MediaReads,
    cover: Cover,
    state: MediaState,
    /// A cover to send: after this round, or once the board's screen is lit again (in the dark
    /// covers wait: 248 KB each, and over weak Wi-Fi a run of them stalled the board's web
    /// server, for a picture nobody sees).
    frame: Option<Vec<u8>>,
    art_timeout: Duration,
    /// What the board was last given, and when: the board's count of the position continues from it.
    sent: Option<(Payload, Instant)>,
    /// The last reading said a track is playing (decides how soon to look again).
    playing: bool,
    /// For the lyrics: what the board was given, published once something has been sent this
    /// session.
    shared: MediaSent,
    /// This round's reading, published to `shared` once its message is queued (`sent`).
    read_now: Option<SentMedia>,
    /// The lyrics feed's: the board drops its lyrics with the track, so after a `forgot` they
    /// are said again once `media` has gone.
    lyrics: Option<Refresher>,
    /// The board forgot and its `media` has not gone out again yet.
    forgotten: bool,
}

/// Whether `payload` says nothing the board doesn't already show, given `sent` at `sent_at`:
/// everything equal except a position that is where the board's own count has got to.
fn board_already_shows(sent: &(Payload, Instant), payload: &Payload, now: Instant) -> bool {
    let (before, sent_at) = sent;
    let strip = |p: &Payload| {
        let mut p = p.clone();
        p.remove("position_s");
        p
    };
    if strip(before) != strip(payload) {
        return false;
    }
    let playing = payload.get("playing").and_then(Value::as_bool) == Some(true);
    if !playing {
        // Paused or stopped: the board's position doesn't move, so it must be equal.
        return before.get("position_s") == payload.get("position_s");
    }
    let since = now.saturating_duration_since(*sent_at);
    if since >= POSITION_RESYNC {
        return false;
    }
    let (Some(then), Some(now_pos)) = (
        before.get("position_s").and_then(Value::as_i64),
        payload.get("position_s").and_then(Value::as_i64),
    ) else {
        return before.get("position_s") == payload.get("position_s");
    };
    let mut expected = then + since.as_secs() as i64;
    if let Some(d) = payload.get("duration_s").and_then(Value::as_i64) {
        expected = expected.min(d); // the board's count stops at the end
    }
    (now_pos - expected).abs() <= POSITION_SLACK_S
}

impl MediaFeed {
    pub fn new(provider: Arc<dyn MediaProvider>, signal: CoverSignal, state: MediaState) -> Self {
        let mut caps = provider.capabilities();
        if caps.contains(&"media") {
            caps.push("media.art"); // the image decoder is built in: art is always possible
        }
        Self {
            caps,
            reads: MediaReads::new(provider),
            cover: Cover::new(signal),
            state,
            frame: None,
            art_timeout: ART_TIMEOUT,
            sent: None,
            playing: false,
            shared: MediaSent::default(),
            read_now: None,
            lyrics: None,
            forgotten: false,
        }
    }

    /// Has the lyrics feed send again once `media` has followed the board's `forgot`: both feeds
    /// answer it at the same time, and lyrics that come before their track are dropped.
    pub fn with_lyrics(mut self, refresh: Refresher) -> Self {
        self.lyrics = Some(refresh);
        self
    }

    /// Publishes what the board was given to `shared` (the lyrics feed's view of the track).
    pub fn with_sent(mut self, shared: MediaSent) -> Self {
        self.shared = shared;
        self
    }

    /// Asks the player through `reads` (the integration's) instead of threads of its own.
    pub fn reading_through(mut self, reads: MediaReads) -> Self {
        self.reads = reads;
        self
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
    fn label(&self) -> &'static str {
        "Music"
    }
    fn policy(&self) -> Policy {
        // A round may wait for the player (6 s) and for its cover (12 s): the runner's limit is above that.
        // `always`: this feed holds back what the board already shows itself (see
        // `board_already_shows`), so the runner must send whatever a round returns, even if it
        // equals the last message (a seek back to the same position).
        Policy {
            timeout: Duration::from_secs(25),
            always: true,
            dark: Some(PLAYING_POLL),
            ..Policy::new(PLAYING_POLL)
        }
    }
    fn end(&mut self) {
        // No session: the player is not asked, the cover and the player's thread are let go.
        locked(&self.reads.now).pause();
        locked(&self.reads.art).pause();
        self.shared.set(None);
    }
    fn capabilities(&self) -> Vec<&'static str> {
        self.caps.clone()
    }
    fn begin(&mut self, welcome: &Welcome) {
        self.frame = None;
        self.sent = None; // a board that just connected has nothing
        self.forgotten = false;
        self.read_now = None;
        self.shared.set(None);
        self.cover.begin(welcome.art_max);
    }
    fn round(&mut self, round: &Round) -> Result<Reading, String> {
        match round.again {
            Again::No => {}
            Again::Asked => self.sent = None,
            Again::Forgot => {
                self.sent = None;
                self.forgotten = true;
                self.cover.forget(); // the board dropped the cover too: it comes again with the reading
            }
        }
        self.read_now = None;
        let np = locked(&self.reads.now).poll(MEDIA_TIMEOUT)?;
        // `position_s: 0` is sent (Python leaves a zero position out): a deliberate change, the
        // board shows 0:00 for a track that has just begun instead of an unknown position.
        let mut payload = np.to_payload();
        self.playing = np.playing;
        self.state.set(&payload);
        let text = |key: &str| payload.get(key).and_then(Value::as_str).map(String::from);
        self.read_now = Some(SentMedia {
            title: text("title"),
            artist: text("artist"),
            album: np
                .album
                .as_deref()
                .map(|a| printable(a, MAX_ALBUM_BYTES))
                .filter(|a| !a.is_empty()),
            duration_s: np.duration_s.unwrap_or(0),
            position_s: np.position_s.unwrap_or(0),
            playing: np.playing,
            at: Instant::now(),
        });
        let (art, art_timeout) = (&self.reads.art, self.art_timeout);
        let frame = self.cover.frame(
            np.title.as_deref(),
            np.artist.as_deref(),
            Instant::now(),
            || {
                // `poll_fresh`: a cover that came in late for the previous track is not this one's.
                locked(art)
                    .poll_fresh(art_timeout)
                    .ok()
                    .flatten()
                    .filter(|b| b.len() <= art::MAX_COVER_BYTES)
            },
        );
        if frame.is_some() {
            self.frame = frame; // in place of one still held for an earlier track
        }
        if let Some(accent) = &self.cover.accent
            && np.title.as_deref().is_some_and(|t| !t.is_empty())
        {
            payload.insert("accent".into(), accent.clone().into());
        }
        let titled = payload
            .get("title")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.is_empty());
        let detail = Some(
            match (np.playing, titled) {
                (true, _) => "Playing",
                (false, true) => "Paused",
                (false, false) => "Nothing playing",
            }
            .to_string(),
        );
        // In the dark the cover waits for the screen to light (`dark` in the policy brings the
        // round that sends it).
        let frames = if round.lit {
            self.frame
                .take()
                .map(Outgoing::Binary)
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        let next = (!self.playing).then_some(IDLE_POLL);
        let now = Instant::now();
        let message = if self
            .sent
            .as_ref()
            .is_some_and(|sent| board_already_shows(sent, &payload, now))
        {
            // Nothing to send, so nothing waits for a message: the lyrics' view moves on now (one
            // that is sent moves on only once queued, `sent`, so it never runs ahead of it).
            if let Some(read) = self.read_now.take() {
                self.shared.set(Some(read));
            }
            None
        } else {
            self.sent = Some((payload.clone(), now));
            Some(payload)
        };
        Ok(Reading {
            message,
            frames,
            next,
            detail,
            trouble: None,
        })
    }
    fn sent(&mut self) {
        if let Some(read) = self.read_now.take() {
            self.shared.set(Some(read));
        }
        if std::mem::take(&mut self.forgotten)
            && let Some(lyrics) = &self.lyrics
        {
            lyrics.refresh();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    /// One round with the screen lit or not: its message and its frames.
    fn turn(f: &mut MediaFeed, lit: bool, again: Again) -> (Option<Payload>, Vec<Outgoing>) {
        let r = f.round(&Round { lit, again }).unwrap();
        (r.message, r.frames)
    }

    /// One round with the screen lit: its message.
    fn read(f: &mut MediaFeed) -> Option<Payload> {
        turn(f, true, Again::No).0
    }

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
            screen_on: true,
            trial: None,
        });
        let (payload, frames) = turn(&mut f, true, Again::No);
        let payload = payload.unwrap();
        assert_eq!(payload["title"], json!("Song"));
        assert_eq!(payload["accent"], json!("#1EBF57"));
        assert_eq!(frames.len(), 1);
        let Outgoing::Binary(bytes) = &frames[0] else {
            panic!()
        };
        assert!(bytes.starts_with(b"BA") && bytes.len() == 8 + 352 * 352 * 2);
        // the same track again: nothing to send, no new frame
        let (payload, frames) = turn(&mut f, true, Again::No);
        assert!(payload.is_none() && frames.is_empty());
    }

    /// While the board is dark the words go out but the cover waits; the last one goes on waking.
    #[test]
    fn a_cover_waits_while_the_board_is_dark() {
        let welcome = Welcome {
            firmware: None,
            art_max: Some(352),
            screen_on: false,
            trial: None,
        };
        let full = |out: Vec<Outgoing>| match &out[..] {
            [Outgoing::Binary(b)] => b.len() == 8 + 352 * 352 * 2,
            other => panic!("one cover, not {other:?}"),
        };
        let (mut f, fake) = feed(playing("One"), Some(png()));
        f.begin(&welcome);
        let (payload, frames) = turn(&mut f, false, Again::No);
        let payload = payload.unwrap();
        assert_eq!(payload["title"], json!("One"));
        assert_eq!(payload["accent"], json!("#1EBF57"), "known already");
        assert!(frames.is_empty(), "the cover is held");
        // Another track, still dark: its cover replaces the one held, and outlasts quiet rounds.
        *fake.now.lock().unwrap() = playing("Two");
        let (payload, frames) = turn(&mut f, false, Again::No);
        assert_eq!(payload.unwrap()["title"], json!("Two"));
        assert!(frames.is_empty());
        let (payload, frames) = turn(&mut f, false, Again::No);
        assert!(payload.is_none() && frames.is_empty());
        // Awake: one cover, once, though there is no news about the track.
        let (payload, frames) = turn(&mut f, true, Again::No);
        assert!(payload.is_none());
        assert!(full(frames), "the held cover");
        let (payload, frames) = turn(&mut f, true, Again::No);
        assert!(payload.is_none() && frames.is_empty());

        // The session ends with one held: the next session starts from its own.
        *fake.now.lock().unwrap() = playing("Three");
        assert!(turn(&mut f, false, Again::No).1.is_empty());
        f.begin(&welcome);
        assert!(full(turn(&mut f, true, Again::No).1), "one cover, not two");
    }

    #[test]
    fn the_player_is_asked_every_two_seconds_at_most_in_the_dark() {
        let (f, _) = feed(NowPlaying::default(), None);
        assert_eq!(f.policy().dark, Some(Duration::from_secs(2)));
    }

    #[test]
    fn nothing_playing_sends_playing_false_and_a_blank_cover_once() {
        let (mut f, _) = feed(NowPlaying::default(), None);
        f.begin(&Welcome {
            firmware: None,
            art_max: None,
            screen_on: true,
            trial: None,
        });
        let (payload, frames) = turn(&mut f, true, Again::No);
        assert_eq!(Value::Object(payload.unwrap()), json!({"playing": false}));
        assert_eq!(frames.len(), 1, "the blank cover");
        let (payload, frames) = turn(&mut f, true, Again::No);
        assert!(payload.is_none(), "unchanged: not sent again");
        assert!(frames.is_empty());
    }

    fn at(position_s: i64) -> Payload {
        json!({"playing": true, "title": "T", "position_s": position_s, "duration_s": 200})
            .as_object()
            .unwrap()
            .clone()
    }

    #[test]
    fn a_position_the_board_counts_to_itself_is_not_sent() {
        let t0 = Instant::now();
        let sent = (at(10), t0);
        let later = |s: u64| t0 + Duration::from_secs(s);
        // ten seconds on, the player says 20 (or one off either way): the board's count agrees
        for p in [19, 20, 21, 22] {
            assert!(board_already_shows(&sent, &at(p), later(10)), "{p}");
        }
        // a seek forward or back, or a stall, is not what the board counts
        for p in [10, 5, 60, 25] {
            assert!(!board_already_shows(&sent, &at(p), later(10)), "{p}");
        }
        // ... and the count is pulled back to the player every POSITION_RESYNC
        assert!(board_already_shows(&sent, &at(39), later(29)));
        assert!(!board_already_shows(&sent, &at(40), later(30)));
    }

    #[test]
    fn the_boards_count_stops_at_the_end_of_the_track() {
        let t0 = Instant::now();
        let sent = (at(195), t0);
        assert!(board_already_shows(
            &sent,
            &at(200),
            t0 + Duration::from_secs(20)
        ));
    }

    #[test]
    fn a_pause_a_new_track_or_a_moved_paused_position_is_sent() {
        let t0 = Instant::now();
        let now = t0 + Duration::from_secs(4);
        let sent = (at(10), t0);
        let mut paused = at(14);
        paused.insert("playing".into(), false.into());
        assert!(!board_already_shows(&sent, &paused, now));
        let mut other = at(14);
        other.insert("title".into(), "U".into());
        assert!(!board_already_shows(&sent, &other, now));
        // paused stays paused at the same place: nothing to say; a seek while paused: say it
        let still = (paused.clone(), t0);
        assert!(board_already_shows(&still, &paused, now));
        let mut moved = paused.clone();
        moved.insert("position_s".into(), 90.into());
        assert!(!board_already_shows(&still, &moved, now));
    }

    #[test]
    fn a_playing_track_sends_its_position_only_when_it_stops_following_the_board() {
        let (mut f, fake) = feed(
            NowPlaying {
                position_s: Some(10),
                duration_s: Some(200),
                ..playing("Song")
            },
            None,
        );
        f.begin(&Welcome {
            firmware: None,
            art_max: None,
            screen_on: true,
            trial: None,
        });
        assert!(read(&mut f).is_some(), "the first reading");
        // a second later the player says 11: the board counted that itself
        fake.now.lock().unwrap().position_s = Some(11);
        assert!(read(&mut f).is_none());
        // a seek in the player
        fake.now.lock().unwrap().position_s = Some(120);
        assert_eq!(read(&mut f).unwrap()["position_s"], json!(120));
        // an action asked for a refresh: sent although nothing changed
        assert!(turn(&mut f, true, Again::Asked).0.is_some());
        assert!(read(&mut f).is_none());
        // a pause
        fake.now.lock().unwrap().playing = false;
        assert_eq!(read(&mut f).unwrap()["playing"], json!(false));
    }

    #[test]
    fn a_board_that_forgot_gets_the_reading_and_the_cover_again_but_an_action_only_the_reading() {
        let (mut f, _) = feed(playing("Song"), Some(png()));
        f.begin(&Welcome {
            firmware: None,
            art_max: Some(352),
            screen_on: true,
            trial: None,
        });
        let covers = |f: &mut MediaFeed, again| {
            turn(f, true, again)
                .1
                .into_iter()
                .filter(|o| matches!(o, Outgoing::Binary(_)))
                .count()
        };
        assert_eq!(covers(&mut f, Again::No), 1);
        assert_eq!(covers(&mut f, Again::No), 0);
        // an action's refresh: the reading, not the cover
        assert_eq!(covers(&mut f, Again::Asked), 0);
        let (payload, frames) = turn(&mut f, true, Again::Forgot);
        assert!(
            payload.is_some(),
            "the reading is sent whatever the board shows"
        );
        assert_eq!(frames.len(), 1, "and the cover");
    }

    #[test]
    fn the_status_page_detail_is_playing_paused_or_nothing() {
        let (mut f, fake) = feed(playing("Song"), None);
        assert_eq!(f.label(), "Music");
        let detail = |f: &mut MediaFeed| f.round(&Round::default()).unwrap().detail;
        assert_eq!(detail(&mut f).as_deref(), Some("Playing"));
        fake.now.lock().unwrap().playing = false;
        assert_eq!(detail(&mut f).as_deref(), Some("Paused"));
        *fake.now.lock().unwrap() = NowPlaying::default();
        assert_eq!(detail(&mut f).as_deref(), Some("Nothing playing"));
    }

    #[test]
    fn the_player_is_asked_less_often_while_nothing_plays() {
        let (mut f, fake) = feed(NowPlaying::default(), None);
        assert_eq!(f.policy().period, PLAYING_POLL);
        assert!(f.policy().always, "this feed decides what is sent");
        let next = |f: &mut MediaFeed| f.round(&Round::default()).unwrap().next;
        assert_eq!(next(&mut f), Some(IDLE_POLL));
        *fake.now.lock().unwrap() = playing("Song");
        assert_eq!(next(&mut f), None, "playing: the policy's period");
    }

    #[test]
    fn the_player_thread_ends_with_the_session_and_comes_back_with_the_next() {
        let (mut f, _) = feed(playing("Song"), None);
        let welcome = Welcome {
            firmware: None,
            art_max: None,
            screen_on: true,
            trial: None,
        };
        f.begin(&welcome);
        assert!(read(&mut f).is_some());
        assert!(locked(&f.reads.now).is_running());
        f.end();
        assert!(!locked(&f.reads.now).is_running() && !locked(&f.reads.art).is_running());
        f.begin(&welcome);
        assert!(read(&mut f).is_some(), "a new session starts afresh");
        assert!(locked(&f.reads.now).is_running());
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
        let a = read(&mut f).unwrap();
        assert_eq!(a.get("accent"), None, "A's cover did not arrive in time");
        std::thread::sleep(Duration::from_millis(450)); // A's cover is now sitting there, late
        *slow.now.lock().unwrap() = playing("B");
        let b = read(&mut f).unwrap();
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
        assert_eq!((len("title"), len("artist"), len("app")), (94, 95, 64));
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
        read(&mut f);
        let seen = state.snapshot();
        assert_eq!(
            (seen.get("duration_s"), seen.get("can_seek")),
            (Some(&json!(200)), Some(&json!(true)))
        );
    }
    #[test]
    fn a_hostile_album_is_cleaned_and_clipped() {
        let shared = MediaSent::default();
        let fake = Arc::new(Fake {
            now: Mutex::new(NowPlaying {
                album: Some(format!("A\u{1b}[2J\r\n{}", "b".repeat(1000))),
                ..playing("Song")
            }),
            art: None,
        });
        let mut f = MediaFeed::new(fake, CoverSignal::new(), MediaState::default())
            .with_sent(shared.clone());
        assert!(read(&mut f).is_some());
        f.sent();
        let album = shared.get().unwrap().album.unwrap();
        assert!(album.len() <= MAX_ALBUM_BYTES && album.starts_with("A[2J"));
        assert!(!album.contains(['\u{1b}', '\r', '\n']));
    }

    #[test]
    fn what_was_read_and_sent_is_shared_for_the_lyrics() {
        let shared = MediaSent::default();
        let fake = Arc::new(Fake {
            now: Mutex::new(NowPlaying {
                album: Some("Album".into()),
                position_s: Some(5),
                duration_s: Some(200),
                ..playing("Song")
            }),
            art: None,
        });
        let mut f = MediaFeed::new(fake.clone(), CoverSignal::new(), MediaState::default())
            .with_sent(shared.clone());
        f.begin(&Welcome {
            firmware: None,
            art_max: None,
            screen_on: true,
            trial: None,
        });
        assert_eq!(shared.get(), None, "nothing sent yet");
        assert!(read(&mut f).is_some());
        // the message is not queued yet: not counted
        assert_eq!(shared.get(), None);
        f.sent();
        let got = shared.get().expect("sent");
        assert_eq!(
            (
                got.title.as_deref(),
                got.artist.as_deref(),
                got.album.as_deref()
            ),
            (Some("Song"), Some("Band"), Some("Album"))
        );
        assert_eq!(
            (got.position_s, got.duration_s, got.playing),
            (5, 200, true)
        );
        // the board already shows the next reading: nothing is sent, and it is still counted
        std::thread::sleep(Duration::from_millis(5));
        assert!(read(&mut f).is_none());
        assert!(
            shared.get().unwrap().at > got.at,
            "the newer reading's time"
        );
        // a new session: the board has nothing, and neither has the lyrics' view
        f.begin(&Welcome {
            firmware: None,
            art_max: None,
            screen_on: true,
            trial: None,
        });
        assert_eq!(shared.get(), None);
        f.end();
        assert_eq!(shared.get(), None);
    }
}
