//! What the running companion knows about itself, for the settings window's Status page
//! (stage E3): whether a session is signed in and since when, and for each feed when it last
//! read something, whether it is in trouble, and a few words about what it read.
//!
//! Only facts the companion already has: `session.rs` and `feed.rs` note them as they go, and
//! nothing here is read from the network or the disk. One `Telemetry` per running companion: the
//! runtime makes it, hands it to each session (`session::Extras`), and its handle's status is
//! `snapshot`. The lights' states are asked of the lights themselves (`set_lights`), not read
//! back from the message sent to the board. Nothing in it is a secret: names of feeds, counts,
//! the board's firmware text and error lines that the log already carries (cleaned with
//! `printable`).

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::text::printable;

/// Longest error line kept for the window.
const ERROR_MAX: usize = 160;

#[derive(Debug, Clone, PartialEq)]
struct FeedRecord {
    name: String,
    /// Unix seconds of the last good read.
    last_ok: Option<f64>,
    error: Option<String>,
    detail: Option<String>,
}

/// One light as the lights feed last described it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightRecord {
    pub id: String,
    pub name: String,
    /// `found`, `searching`, `unreachable`, `scene` or `unknown`.
    pub state: &'static str,
}

#[derive(Debug, Default)]
struct Inner {
    connected_at: Option<f64>,
    firmware: Option<String>,
    feeds: Vec<FeedRecord>,
}

/// Where the lights' states come from: the companion's own lights (`Lights::statuses`).
pub type LightsSource = Arc<dyn Fn() -> Vec<LightRecord> + Send + Sync>;

#[derive(Default)]
pub struct Telemetry {
    inner: Mutex<Inner>,
    lights: OnceLock<LightsSource>,
}

impl std::fmt::Debug for Telemetry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Telemetry")
            .field("inner", &self.inner)
            .finish_non_exhaustive()
    }
}

/// What the window shows, with ages worked out at `now`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Snapshot {
    /// Seconds signed in; None when there is no session.
    pub connected_for_s: Option<u64>,
    pub firmware: Option<String>,
    pub feeds: Vec<FeedSnapshot>,
    pub lights: Vec<LightRecord>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FeedSnapshot {
    pub name: String,
    pub last_ok_age_s: Option<u64>,
    pub error: Option<String>,
    pub detail: Option<String>,
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

impl Telemetry {
    /// From now on the lights' states are asked of `source` while the lights feed runs (once:
    /// a second source is ignored).
    pub fn set_lights(&self, source: LightsSource) {
        let _ = self.lights.set(source);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn session_started(&self, at: f64, firmware: Option<&str>) {
        let mut s = self.lock();
        s.connected_at = Some(at);
        s.firmware = firmware.map(|f| printable(f, 32)).filter(|f| !f.is_empty());
    }

    /// The session is over: nothing is being sent, and what the feeds last read is history.
    pub fn session_ended(&self) {
        let mut s = self.lock();
        s.connected_at = None;
        s.feeds.clear();
    }

    /// The feeds of a new session, none of which has read anything yet.
    pub fn feeds_begin(&self, names: &[&str]) {
        let mut s = self.lock();
        s.feeds = names
            .iter()
            .map(|n| FeedRecord {
                name: printable(n, 32),
                last_ok: None,
                error: None,
                detail: None,
            })
            .collect();
    }

    pub fn feeds_ended(&self) {
        self.lock().feeds.clear();
    }

    /// A good read at `at`; `payload` is what it produced (None: nothing to send this round).
    pub fn feed_read(&self, name: &str, at: f64, payload: Option<&serde_json::Map<String, Value>>) {
        let detail = payload.and_then(|p| describe(name, p));
        let mut s = self.lock();
        if let Some(f) = s.feeds.iter_mut().find(|f| f.name == name) {
            f.last_ok = Some(at);
            f.error = None;
            if payload.is_some() {
                f.detail = detail;
            }
        }
    }

    pub fn feed_failed(&self, name: &str, why: &str) {
        let mut s = self.lock();
        if let Some(f) = s.feeds.iter_mut().find(|f| f.name == name) {
            f.error = Some(printable(why, ERROR_MAX));
        }
    }

    pub fn snapshot(&self, at: f64) -> Snapshot {
        let s = self.lock();
        let age = |t: f64| (at - t).max(0.0) as u64;
        // The lights are told once their feed has read them in this session.
        let lights_read = s
            .feeds
            .iter()
            .any(|f| f.name == "lights" && f.last_ok.is_some());
        let lights = match (self.lights.get(), lights_read) {
            (Some(source), true) => source(),
            _ => Vec::new(),
        };
        let mut feeds: Vec<FeedSnapshot> = s
            .feeds
            .iter()
            .map(|f| FeedSnapshot {
                name: f.name.clone(),
                last_ok_age_s: f.last_ok.map(age),
                error: f.error.clone(),
                detail: f.detail.clone(),
            })
            .collect();
        if lights_read && let Some(f) = feeds.iter_mut().find(|f| f.name == "lights") {
            f.detail = lights_detail(&lights);
        }
        Snapshot {
            connected_for_s: s.connected_at.map(age),
            firmware: s.firmware.clone(),
            feeds,
            lights,
        }
    }
}

/// "1 found, 2 searching": how many lights are in each state (None when there are none).
pub fn lights_detail(lights: &[LightRecord]) -> Option<String> {
    let count = |state: &str| lights.iter().filter(|l| l.state == state).count();
    let (found, searching, unreachable) =
        (count("found"), count("searching"), count("unreachable"));
    let mut parts = Vec::new();
    if found > 0 {
        parts.push(format!("{found} found"));
    }
    if searching > 0 {
        parts.push(format!("{searching} searching"));
    }
    if unreachable > 0 {
        parts.push(format!("{unreachable} unreachable"));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// A few words about a reading. Only feeds whose payload says something useful have a detail
/// (the lights' is worked out from the lights themselves, in `snapshot`).
fn describe(name: &str, payload: &serde_json::Map<String, Value>) -> Option<String> {
    match name {
        "media" => {
            let title = payload
                .get("title")
                .and_then(Value::as_str)
                .is_some_and(|t| !t.is_empty());
            let text = match (payload.get("playing").and_then(Value::as_bool), title) {
                (Some(true), _) => "Playing",
                (_, true) => "Paused",
                _ => "Nothing playing",
            };
            Some(text.into())
        }
        _ => None,
    }
}

/// Notes a signed-in session until the guard is dropped (also when the session's task is
/// aborted or its runtime is dropped).
pub struct SessionGuard(Arc<Telemetry>);

impl SessionGuard {
    pub fn start(telemetry: Arc<Telemetry>, firmware: Option<&str>) -> Self {
        telemetry.session_started(now(), firmware);
        Self(telemetry)
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.0.session_ended();
    }
}

/// Notes the feeds of a session until the guard is dropped.
pub struct FeedsGuard(Arc<Telemetry>);

impl FeedsGuard {
    pub fn start(telemetry: Arc<Telemetry>, names: &[&str]) -> Self {
        telemetry.feeds_begin(names);
        Self(telemetry)
    }
}

impl Drop for FeedsGuard {
    fn drop(&mut self) {
        self.0.feeds_ended();
    }
}

impl Telemetry {
    /// A good read now.
    pub fn read_now(&self, name: &str, payload: Option<&serde_json::Map<String, Value>>) {
        self.feed_read(name, now(), payload);
    }

    /// What the window shows now.
    pub fn snapshot_now(&self) -> Snapshot {
        self.snapshot(now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(v: Value) -> serde_json::Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn nothing_is_known_before_a_session() {
        let t = Telemetry::default();
        assert_eq!(t.snapshot(100.0), Snapshot::default());
    }

    #[test]
    fn a_session_and_its_feeds_are_counted_from_when_they_started_and_read() {
        let t = Telemetry::default();
        t.session_started(1_000.0, Some("1.2.3\u{1b}[0m"));
        t.feeds_begin(&["stats", "media"]);
        let s = t.snapshot(1_060.0);
        assert_eq!(s.connected_for_s, Some(60));
        assert_eq!(s.firmware.as_deref(), Some("1.2.3[0m"));
        assert_eq!(s.feeds.len(), 2);
        assert_eq!(
            s.feeds[0].last_ok_age_s, None,
            "nothing read yet is unknown"
        );
        t.feed_read("media", 1_050.0, Some(&map(json!({"playing": true}))));
        t.feed_read("stats", 1_055.0, None);
        let s = t.snapshot(1_060.0);
        assert_eq!(s.feeds[1].last_ok_age_s, Some(10));
        assert_eq!(s.feeds[1].detail.as_deref(), Some("Playing"));
        assert_eq!(s.feeds[0].last_ok_age_s, Some(5));
        assert_eq!(s.feeds[0].detail, None);
    }

    #[test]
    fn a_failure_shows_until_the_next_good_read_and_keeps_the_last_time() {
        let t = Telemetry::default();
        t.feeds_begin(&["github"]);
        t.feed_read("github", 10.0, None);
        t.feed_failed("github", "rate limited\u{7}");
        let f = &t.snapshot(20.0).feeds[0];
        assert_eq!(f.error.as_deref(), Some("rate limited"));
        assert_eq!(f.last_ok_age_s, Some(10));
        t.feed_read("github", 25.0, None);
        assert_eq!(t.snapshot(30.0).feeds[0].error, None);
    }

    #[test]
    fn a_feed_that_was_not_started_is_ignored_and_the_end_forgets_everything() {
        let t = Telemetry::default();
        t.feed_read("ghost", 1.0, None);
        t.feed_failed("ghost", "x");
        assert!(t.snapshot(2.0).feeds.is_empty());
        t.session_started(1.0, None);
        t.feeds_begin(&["lights"]);
        t.session_ended();
        assert_eq!(t.snapshot(5.0), Snapshot::default());
    }

    #[test]
    fn the_lights_are_asked_of_the_lights_once_their_feed_has_read() {
        let record = |id: &str, state| LightRecord {
            id: id.into(),
            name: id.into(),
            state,
        };
        let lights = vec![
            record("desk", "found"),
            record("strip", "searching"),
            record("tv", "unreachable"),
            record("movie", "scene"),
        ];
        let given = lights.clone();
        let t = Telemetry::default();
        t.set_lights(Arc::new(move || given.clone()));
        t.feeds_begin(&["lights"]);
        assert!(
            t.snapshot(1.0).lights.is_empty(),
            "not before the first read"
        );
        t.feed_read("lights", 1.0, Some(&map(json!({"lights": []}))));
        let s = t.snapshot(1.0);
        assert_eq!(s.lights, lights);
        assert_eq!(
            s.feeds[0].detail.as_deref(),
            Some("1 found, 1 searching, 1 unreachable")
        );
        t.feeds_ended();
        assert!(t.snapshot(2.0).lights.is_empty(), "nor after the session");
    }

    #[test]
    fn media_detail_is_playing_paused_or_nothing() {
        let d = |v: Value| describe("media", &map(v)).unwrap();
        assert_eq!(d(json!({"playing": true, "title": "x"})), "Playing");
        assert_eq!(d(json!({"playing": false, "title": "x"})), "Paused");
        assert_eq!(d(json!({"playing": false})), "Nothing playing");
    }
}
