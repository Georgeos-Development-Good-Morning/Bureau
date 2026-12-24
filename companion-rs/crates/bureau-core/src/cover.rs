//! The album cover the board is showing: which track it belongs to, how big this board takes
//! it over this link, and when a cover that failed to load is tried again.

use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::art::{self, ART_SIZE};
use crate::diag;

pub const ART_RETRIES: u32 = 2; // more tries for a cover that failed to load...
pub const ART_RETRY: Duration = Duration::from_secs(10); // ...at least this far apart
pub const WEAK_RSSI_DBM: i64 = -67; // below this, send small album art...
pub const STRONG_RSSI_DBM: i64 = -62; // ...until the board's signal is back above this

const NO_SIGNAL: i64 = i64::MIN;
/// A saved signal older than this is not trusted: the board may have moved.
const SAVED_SIGNAL_MAX_AGE_S: f64 = 3600.0;

/// The board's Wi-Fi strength (its `diag`), handed from the task that hears it to the feed that
/// sends covers. 248 KB frames over a poor link stalled the board's web server long enough to
/// drop the connection (seen at -72 dBm).
#[derive(Clone)]
pub struct CoverSignal(Arc<AtomicI64>);

impl CoverSignal {
    pub fn new() -> Self {
        Self(Arc::new(AtomicI64::new(NO_SIGNAL)))
    }
    /// The signal the board last reported (its saved `board-diag.json`), when that is under an
    /// hour old: a session's first cover goes out before the board's first `diag` can be read,
    /// so without this a weak board got a full-size cover on every reconnect.
    pub fn from_saved(saved: Option<&Map<String, Value>>, now: f64) -> Self {
        let s = Self::new();
        let Some(saved) = saved else { return s };
        let age = saved
            .get("received_at")
            .and_then(Value::as_f64)
            .map(|at| now - at);
        if age.is_some_and(|a| (0.0..=SAVED_SIGNAL_MAX_AGE_S).contains(&a)) {
            s.set(diag::rssi(&diag::clean_diag(saved)));
        }
        s
    }

    pub fn set(&self, rssi: Option<i64>) {
        self.0.store(rssi.unwrap_or(NO_SIGNAL), Ordering::Relaxed);
    }
    fn get(&self) -> Option<i64> {
        Some(self.0.load(Ordering::Relaxed)).filter(|v| *v != NO_SIGNAL)
    }
}

impl Default for CoverSignal {
    fn default() -> Self {
        Self::new()
    }
}

type Track = (Option<String>, Option<String>);

/// A cover this large takes a noticeable moment to decode...
const BIG_COVER: u64 = 4_000_000;
/// ...so someone skipping through tracks has at most one decoded per this long; the board shows
/// no cover until then.
const BIG_COVER_GAP: Duration = Duration::from_secs(3);

/// What the last decode made, for the next track of the same album.
struct Made {
    /// Of the image's bytes, and the size it was made for.
    key: (u64, usize, u16),
    frame: Vec<u8>,
    accent: Option<String>,
}

pub struct Cover {
    /// The accent colour of the cover the board has.
    pub accent: Option<String>,
    size: u16,
    board_size: u16,
    rssi: Option<i64>,
    signal: CoverSignal,
    track: Option<Track>,
    tries: u32,
    retry_at: Option<Instant>,
    made: Option<Made>,
    /// No big cover is decoded before this.
    big_at: Option<Instant>,
    /// This track's cover waits for `big_at`.
    held: bool,
    /// A size change was already logged at info this session (the board drives these).
    logged_change: bool,
}

impl Cover {
    pub fn new(signal: CoverSignal) -> Self {
        Self {
            accent: None,
            size: ART_SIZE,
            board_size: ART_SIZE,
            rssi: None,
            signal,
            track: None,
            tries: 0,
            retry_at: None,
            made: None,
            big_at: None,
            held: false,
            logged_change: false,
        }
    }

    /// What is sent now (smaller while the board's Wi-Fi is weak).
    pub fn size(&self) -> u16 {
        self.size
    }

    /// A new session: the board has no cover yet, and its `welcome` says what size it takes.
    pub fn begin(&mut self, art_max: Option<u32>) {
        self.track = None;
        self.accent = None;
        self.logged_change = false;
        self.board_size = art::size_for(art_max);
        let weak = self.rssi.is_some_and(|r| r < WEAK_RSSI_DBM);
        self.size = if weak {
            ART_SIZE.min(self.board_size)
        } else {
            self.board_size
        };
    }

    /// The board dropped its cover (`forgot`): the cover of the track playing is sent again, from
    /// the decode kept (the player is asked for it, nothing more).
    pub fn forget(&mut self) {
        self.track = None;
        self.accent = None;
    }

    /// The board's Wi-Fi strength, with hysteresis: small below -67 dBm, large again above -62.
    pub fn signal(&mut self, rssi: Option<i64>) {
        self.rssi = rssi;
        let Some(r) = rssi else { return };
        if r < WEAK_RSSI_DBM && self.size > ART_SIZE {
            self.log_change(format_args!(
                "board Wi-Fi is weak ({r} dBm): sending smaller album art"
            ));
            self.size = ART_SIZE;
        } else if r >= STRONG_RSSI_DBM && self.size < self.board_size {
            self.log_change(format_args!(
                "board Wi-Fi is good again ({r} dBm): full-size album art"
            ));
            self.size = self.board_size;
        }
    }

    /// The first size change of a session at info, the rest at debug: a board that swings
    /// across the thresholds cannot fill the log.
    fn log_change(&mut self, line: std::fmt::Arguments<'_>) {
        if self.logged_change {
            tracing::debug!("{line}");
        } else {
            self.logged_change = true;
            tracing::info!("{line}");
        }
    }

    /// The cover to send when the track changes; None when the board already has it. `artwork`
    /// reads the player's cover (called only when there is a track and a try to make). Also
    /// works out the cover's accent colour from the same decode.
    pub fn frame(
        &mut self,
        title: Option<&str>,
        artist: Option<&str>,
        now: Instant,
        artwork: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<Vec<u8>> {
        let latest = self.signal.get();
        if latest != self.rssi {
            self.signal(latest);
        }
        let track: Track = (title.map(String::from), artist.map(String::from));
        let mut retry = false;
        if self.track.as_ref() == Some(&track) {
            // The cover failed to load: a few more tries for this track, spaced out.
            let due = self.retry_at.is_some_and(|t| now >= t);
            let due = if self.held {
                self.big_at.is_none_or(|t| now >= t)
            } else {
                0 < self.tries && self.tries <= ART_RETRIES && due
            };
            if !due {
                return None;
            }
            retry = true;
        } else {
            self.tries = 0;
        }
        self.track = Some(track);
        self.held = false;
        if !retry {
            self.accent = None;
        }
        let has_title = title.is_some_and(|t| !t.is_empty());
        let encoded = if has_title {
            artwork().and_then(|image| self.encode(&image, now))
        } else {
            None
        };
        if let Some(frame) = encoded {
            self.tries = 0;
            return Some(frame);
        }
        if !self.held && has_title && self.tries <= ART_RETRIES {
            self.tries += 1;
            self.retry_at = Some(now + ART_RETRY);
        }
        // The board already shows the blank cover on a retry: do not resend it.
        if retry {
            None
        } else {
            Some(art::clear_frame())
        }
    }

    /// The frame of this image (and `self.accent`), decoded only if the last one was another:
    /// the tracks of an album bring the same cover each time. None for what is no cover, and for
    /// a big one that has to wait (`self.held`).
    fn encode(&mut self, image: &[u8], now: Instant) -> Option<Vec<u8>> {
        let mut hasher = std::hash::DefaultHasher::new();
        image.hash(&mut hasher);
        let key = (hasher.finish(), image.len(), self.size);
        if let Some(made) = self.made.as_ref().filter(|m| m.key == key) {
            self.accent.clone_from(&made.accent);
            return Some(made.frame.clone());
        }
        if art::pixels(image).is_some_and(|n| n > BIG_COVER) {
            if self.big_at.is_some_and(|t| now < t) {
                self.held = true;
                return None;
            }
            self.big_at = Some(now + BIG_COVER_GAP);
        }
        let done = art::process(image, self.size, true);
        self.accent.clone_from(&done.accent);
        let frame = done.frame?;
        self.made = Some(Made {
            key,
            frame: frame.clone(),
            accent: done.accent,
        });
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ART_SIZE, ART_SIZE_LARGE, clear_frame, rgb565};
    use image::{ImageFormat, Rgb, RgbImage};
    use serde_json::json;
    use std::cell::Cell;

    fn saved(json: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        json.as_object().unwrap().clone()
    }

    #[test]
    fn a_recent_saved_signal_is_known_before_the_first_diag() {
        let s = CoverSignal::from_saved(
            Some(&saved(json!({"rssi": -71, "received_at": 1000}))),
            1600.0,
        );
        assert_eq!(s.get(), Some(-71));
    }

    #[test]
    fn an_old_missing_or_bad_saved_signal_is_unknown() {
        let old = saved(json!({"rssi": -71, "received_at": 1000}));
        assert_eq!(
            CoverSignal::from_saved(Some(&old), 1000.0 + 3601.0).get(),
            None
        );
        assert_eq!(CoverSignal::from_saved(None, 1000.0).get(), None);
        let no_time = saved(json!({"rssi": -71}));
        assert_eq!(CoverSignal::from_saved(Some(&no_time), 1000.0).get(), None);
        let out_of_range = saved(json!({"rssi": 40, "received_at": 1000}));
        assert_eq!(
            CoverSignal::from_saved(Some(&out_of_range), 1000.0).get(),
            None
        );
        let future = saved(json!({"rssi": -71, "received_at": 5000}));
        assert_eq!(CoverSignal::from_saved(Some(&future), 1000.0).get(), None);
    }

    #[test]
    fn the_first_cover_of_a_session_is_small_when_the_saved_signal_is_weak() {
        let signal = CoverSignal::from_saved(
            Some(&saved(json!({"rssi": -71, "received_at": 1000}))),
            1000.0,
        );
        let mut c = Cover::new(signal);
        c.begin(Some(u32::MAX));
        let frame = c.frame(Some("t"), Some("a"), Instant::now(), || {
            Some(png([200, 10, 10], 400, 400))
        });
        assert!(frame.is_some());
        assert_eq!(c.size(), ART_SIZE);
    }

    fn png(colour: [u8; 3], w: u32, h: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        RgbImage::from_pixel(w, h, Rgb(colour))
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn size_of(frame: &[u8]) -> usize {
        (((frame.len() - 8) / 2) as f64).sqrt() as usize
    }

    const SONG: (Option<&str>, Option<&str>) = (Some("Song"), Some("Band"));

    #[test]
    fn only_the_first_size_change_of_a_session_is_an_info_line() {
        let mut cover = Cover::new(CoverSignal::new());
        cover.begin(Some(u32::MAX));
        assert!(!cover.logged_change);
        cover.signal(Some(-80));
        assert!(cover.logged_change, "the first change is the info one");
        cover.signal(Some(-50));
        cover.signal(Some(-80));
        assert!(cover.logged_change, "later ones stay at debug");
        cover.begin(Some(u32::MAX));
        assert!(!cover.logged_change, "a new session logs its first again");
    }

    /// The player's cover, as the closure Cover asks, counting calls.
    struct Artwork {
        image: Cell<Option<Vec<u8>>>,
        calls: Cell<u32>,
    }
    impl Artwork {
        fn new(image: Option<Vec<u8>>) -> Self {
            Self {
                image: Cell::new(image),
                calls: Cell::new(0),
            }
        }
        fn get(&self) -> Option<Vec<u8>> {
            self.calls.set(self.calls.get() + 1);
            let image = self.image.take();
            self.image.set(image.clone());
            image
        }
    }

    fn ask(
        c: &mut Cover,
        track: (Option<&str>, Option<&str>),
        now: Instant,
        a: &Artwork,
    ) -> Option<Vec<u8>> {
        c.frame(track.0, track.1, now, || a.get())
    }

    #[test]
    fn skipping_through_big_covers_decodes_one_at_a_time_and_never_shows_the_wrong_one() {
        let big = |colour| Artwork::new(Some(png(colour, 2100, 2000)));
        let (one, two, small) = (
            big([200, 10, 10]),
            big([10, 10, 200]),
            Artwork::new(Some(png([10, 200, 10], 64, 64))),
        );
        let mut c = Cover::new(CoverSignal::new());
        let t = Instant::now();
        let s = Duration::from_secs;
        assert!(ask(&mut c, (Some("1"), None), t, &one).unwrap().len() > 8);
        // the next big one, at once: no cover for now, not the last track's
        let second = (Some("2"), None);
        assert_eq!(ask(&mut c, second, t + s(1), &two), Some(clear_frame()));
        assert_eq!(c.accent, None);
        assert_eq!(ask(&mut c, second, t + s(2), &two), None);
        let shown = ask(&mut c, second, t + s(4), &two).expect("its turn");
        assert_eq!(&shown[8..10], &rgb565(1, 1, &[10, 10, 200])[8..]);
        // a small one never waits
        let third = ask(&mut c, (Some("3"), None), t + s(5), &small).unwrap();
        assert!(third.len() > 8);
    }

    #[test]
    fn the_next_track_of_an_album_reuses_the_decoded_cover() {
        let album = Artwork::new(Some(png([200, 10, 10], 2100, 2000)));
        let mut c = Cover::new(CoverSignal::new());
        let t = Instant::now();
        let first = ask(&mut c, (Some("1"), None), t, &album).unwrap();
        let accent = c.accent.clone();
        assert!(accent.is_some());
        let next = ask(&mut c, (Some("2"), None), t, &album);
        assert_eq!(next, Some(first), "no wait: nothing to decode");
        assert_eq!(c.accent, accent);
    }

    #[test]
    fn a_cover_is_sent_once_per_track() {
        let a = Artwork::new(Some(png([0, 0, 255], 64, 64)));
        let mut c = Cover::new(CoverSignal::new());
        let t = Instant::now();
        let first = ask(&mut c, SONG, t, &a).unwrap();
        assert!(first.starts_with(b"BA") && first.len() == 8 + 200 * 200 * 2);
        assert!(ask(&mut c, SONG, t, &a).is_none(), "same track: nothing");
        a.image.set(None);
        assert_eq!(
            ask(&mut c, (Some("Other"), Some("Band")), t, &a),
            Some(clear_frame())
        );
        assert_eq!(
            ask(&mut c, (None, None), t, &a),
            Some(clear_frame()),
            "stopped"
        );
        assert_eq!(a.calls.get(), 2, "nothing playing: not asked");
    }

    #[test]
    fn a_cover_the_board_dropped_is_sent_again_with_its_accent_and_no_more_decoding() {
        let a = Artwork::new(Some(png([29, 185, 84], 64, 64)));
        let mut c = Cover::new(CoverSignal::new());
        let t = Instant::now();
        let first = ask(&mut c, SONG, t, &a).unwrap();
        let accent = c.accent.clone();
        assert!(accent.is_some());
        assert!(ask(&mut c, SONG, t, &a).is_none());
        c.forget();
        assert_eq!(
            ask(&mut c, SONG, t, &a),
            Some(first),
            "the same frame again"
        );
        assert_eq!(c.accent, accent);
        assert!(ask(&mut c, SONG, t, &a).is_none(), "and once");
    }

    #[test]
    fn the_accent_belongs_to_the_cover_the_board_has() {
        let a = Artwork::new(Some(png([29, 185, 84], 64, 64)));
        let mut c = Cover::new(CoverSignal::new());
        let t = Instant::now();
        assert_eq!(c.accent, None);
        ask(&mut c, SONG, t, &a);
        assert_eq!(c.accent.as_deref(), Some("#1EBF57"));
        ask(&mut c, SONG, t, &a);
        assert_eq!(
            c.accent.as_deref(),
            Some("#1EBF57"),
            "kept while the track plays"
        );
        a.image.set(Some(png([128, 128, 128], 64, 64)));
        ask(&mut c, (Some("Grey"), Some("Band")), t, &a);
        assert_eq!(c.accent, None, "a grey cover has none");
    }

    #[test]
    fn a_failed_cover_is_retried_a_bounded_number_of_times() {
        let a = Artwork::new(None);
        let mut c = Cover::new(CoverSignal::new());
        let mut t = Instant::now();
        assert_eq!(
            ask(&mut c, SONG, t, &a),
            Some(clear_frame()),
            "failed: blank for now"
        );
        assert!(ask(&mut c, SONG, t, &a).is_none(), "too soon to try again");
        t += ART_RETRY - Duration::from_millis(500);
        assert!(ask(&mut c, SONG, t, &a).is_none() && a.calls.get() == 1);
        for expected in [2, 3] {
            t += ART_RETRY;
            assert!(
                ask(&mut c, SONG, t, &a).is_none(),
                "the board keeps the blank cover"
            );
            assert_eq!(a.calls.get(), expected);
        }
        t += ART_RETRY;
        assert!(
            ask(&mut c, SONG, t, &a).is_none() && a.calls.get() == 3,
            "then it stops"
        );
    }

    #[test]
    fn a_retry_that_works_is_sent() {
        let a = Artwork::new(None);
        let mut c = Cover::new(CoverSignal::new());
        let mut t = Instant::now();
        ask(&mut c, SONG, t, &a);
        a.image.set(Some(png([0, 0, 255], 64, 64)));
        t += ART_RETRY;
        let f = ask(&mut c, SONG, t, &a).unwrap();
        assert!(f.starts_with(b"BA") && c.accent.is_some());
        t += ART_RETRY;
        assert!(
            ask(&mut c, SONG, t, &a).is_none() && a.calls.get() == 2,
            "the board has it now"
        );
    }

    #[test]
    fn a_new_track_starts_its_retries_afresh() {
        let a = Artwork::new(None);
        let mut c = Cover::new(CoverSignal::new());
        let mut t = Instant::now();
        for _ in 0..4 {
            ask(&mut c, SONG, t, &a);
            t += ART_RETRY;
        }
        assert_eq!(a.calls.get(), 3, "this track is given up on");
        let next = (Some("Next"), Some("Band"));
        assert_eq!(ask(&mut c, next, t, &a), Some(clear_frame()));
        t += ART_RETRY;
        ask(&mut c, next, t, &a);
        assert_eq!(a.calls.get(), 5);
    }

    #[test]
    fn a_new_session_sends_the_cover_again_at_the_boards_size() {
        let a = Artwork::new(Some(png([0, 0, 255], 600, 400)));
        let mut c = Cover::new(CoverSignal::new());
        let t = Instant::now();
        c.begin(None); // an older board doesn't say: the old size
        assert_eq!(
            size_of(&ask(&mut c, SONG, t, &a).unwrap()),
            usize::from(ART_SIZE)
        );
        assert!(ask(&mut c, SONG, t, &a).is_none());
        c.begin(Some(352)); // reconnected: the board has nothing
        assert_eq!(c.accent, None);
        assert_eq!(
            size_of(&ask(&mut c, SONG, t, &a).unwrap()),
            usize::from(ART_SIZE_LARGE)
        );
        c.begin(Some(100));
        let frame = ask(&mut c, SONG, t, &a).unwrap();
        assert_eq!(size_of(&frame), 100, "never more than the board takes");
        assert!(frame.len() <= 8 + 100 * 100 * 2);
    }

    #[test]
    fn covers_shrink_while_the_board_signal_is_weak() {
        let mut c = Cover::new(CoverSignal::new());
        c.begin(Some(352));
        assert_eq!(c.size(), ART_SIZE_LARGE);
        c.signal(Some(-72));
        assert_eq!(c.size(), ART_SIZE);
        c.signal(Some(-65)); // in between: stays small
        assert_eq!(c.size(), ART_SIZE);
        c.signal(Some(-55));
        assert_eq!(c.size(), ART_SIZE_LARGE);
        c.signal(Some(-66)); // in between: stays large
        assert_eq!(c.size(), ART_SIZE_LARGE);
        c.signal(None); // not a reading: nothing changes
        assert_eq!(c.size(), ART_SIZE_LARGE);
        c.begin(None); // an older board: never above its size
        c.signal(Some(-40));
        assert_eq!(c.size(), ART_SIZE);
    }

    #[test]
    fn a_session_that_begins_on_a_weak_link_starts_small() {
        let mut c = Cover::new(CoverSignal::new());
        c.signal(Some(-72));
        c.begin(Some(352));
        assert_eq!(c.size(), ART_SIZE);
    }

    #[test]
    fn the_signal_cell_reaches_the_cover_at_the_next_frame() {
        let signal = CoverSignal::new();
        let mut c = Cover::new(signal.clone());
        c.begin(Some(352));
        let a = Artwork::new(Some(png([0, 0, 255], 64, 64)));
        signal.set(Some(-80));
        assert_eq!(
            size_of(&ask(&mut c, SONG, Instant::now(), &a).unwrap()),
            usize::from(ART_SIZE)
        );
    }
}
