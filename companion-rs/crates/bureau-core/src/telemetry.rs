//! What the running companion knows about itself, for the settings window's Status page
//! (stage E3): whether a session is signed in and since when, and for each feed when it last
//! read something, whether it is in trouble, and a few words about what it read.
//!
//! Only facts the companion already has: `session.rs` and `feed.rs` note them as they go, and
//! nothing here is read from the network or the disk. One registry for the process (the tray app
//! runs one companion at a time); `snapshot` is what the window gets. Nothing in it is a
//! secret: names of feeds, counts, the board's firmware text and error lines that the log
//! already carries (cleaned with `printable`).

use std::sync::Mutex;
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
    lights: Vec<LightRecord>,
}

#[derive(Debug, Default)]
pub struct Telemetry(Mutex<Inner>);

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
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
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
        s.lights.clear();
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
        s.lights.clear();
    }

    pub fn feeds_ended(&self) {
        let mut s = self.lock();
        s.feeds.clear();
        s.lights.clear();
    }

    /// A good read at `at`; `payload` is what it produced (None: nothing to send this round).
    pub fn feed_read(&self, name: &str, at: f64, payload: Option<&serde_json::Map<String, Value>>) {
        let (detail, lights) = payload.map_or((None, None), |p| describe(name, p));
        let mut s = self.lock();
        if let Some(f) = s.feeds.iter_mut().find(|f| f.name == name) {
            f.last_ok = Some(at);
            f.error = None;
            if payload.is_some() {
                f.detail = detail;
            }
        }
        if let Some(lights) = lights {
            s.lights = lights;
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
        Snapshot {
            connected_for_s: s.connected_at.map(age),
            firmware: s.firmware.clone(),
            feeds: s
                .feeds
                .iter()
                .map(|f| FeedSnapshot {
                    name: f.name.clone(),
                    last_ok_age_s: f.last_ok.map(age),
                    error: f.error.clone(),
                    detail: f.detail.clone(),
                })
                .collect(),
            lights: s.lights.clone(),
        }
    }
}

/// A few words about a reading, and (for the lights feed) each light's state. Only feeds whose
/// payload says something useful have a detail.
fn describe(
    name: &str,
    payload: &serde_json::Map<String, Value>,
) -> (Option<String>, Option<Vec<LightRecord>>) {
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
            (Some(text.into()), None)
        }
        "lights" => {
            let lights = lights_of(payload);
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
            let detail = (!parts.is_empty()).then(|| parts.join(", "));
            (detail, Some(lights))
        }
        _ => (None, None),
    }
}

fn lights_of(payload: &serde_json::Map<String, Value>) -> Vec<LightRecord> {
    let Some(list) = payload.get("lights").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let item = item.as_object()?;
            let text = |k: &str| {
                item.get(k)
                    .and_then(Value::as_str)
                    .map(|s| printable(s, 32))
            };
            let id = text("id")?;
            let state = if item.get("kind").and_then(Value::as_str) == Some("scene") {
                "scene"
            } else {
                match item.get("link").and_then(Value::as_str) {
                    None => "found",
                    Some("searching") => "searching",
                    Some("unreachable") => "unreachable",
                    Some(_) => "unknown",
                }
            };
            Some(LightRecord {
                name: text("name").unwrap_or_else(|| id.clone()),
                id,
                state,
            })
        })
        .collect()
}

static GLOBAL: Telemetry = Telemetry(Mutex::new(Inner {
    connected_at: None,
    firmware: None,
    feeds: Vec::new(),
    lights: Vec::new(),
}));

/// The registry of this process.
pub fn global() -> &'static Telemetry {
    &GLOBAL
}

/// Notes a signed-in session until the guard is dropped (also when the session's task is
/// aborted or its runtime is dropped).
pub struct SessionGuard;

impl SessionGuard {
    pub fn start(firmware: Option<&str>) -> Self {
        global().session_started(now(), firmware);
        Self
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        global().session_ended();
    }
}

/// Notes the feeds of a session until the guard is dropped.
pub struct FeedsGuard;

impl FeedsGuard {
    pub fn start(names: &[&str]) -> Self {
        global().feeds_begin(names);
        Self
    }
}

impl Drop for FeedsGuard {
    fn drop(&mut self) {
        global().feeds_ended();
    }
}

pub fn feed_read(name: &str, payload: Option<&serde_json::Map<String, Value>>) {
    global().feed_read(name, now(), payload);
}

pub fn feed_failed(name: &str, why: &str) {
    global().feed_failed(name, why);
}

pub fn snapshot() -> Snapshot {
    global().snapshot(now())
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
    fn the_lights_feed_says_which_lights_were_found() {
        let t = Telemetry::default();
        t.feeds_begin(&["lights"]);
        let payload = map(json!({"lights": [
            {"id": "desk", "name": "Desk lamp", "kind": "light", "on": true},
            {"id": "strip", "name": "Strip", "kind": "light", "link": "searching"},
            {"id": "tv", "name": "TV", "kind": "light", "link": "unreachable"},
            {"id": "movie", "name": "Movie", "kind": "scene"},
            {"id": "odd", "name": "Odd", "kind": "light", "link": "weird"},
            {"name": "no id"}
        ]}));
        t.feed_read("lights", 1.0, Some(&payload));
        let s = t.snapshot(1.0);
        assert_eq!(
            s.lights.iter().map(|l| l.state).collect::<Vec<_>>(),
            ["found", "searching", "unreachable", "scene", "unknown"]
        );
        assert_eq!(
            s.feeds[0].detail.as_deref(),
            Some("1 found, 1 searching, 1 unreachable")
        );
    }

    #[test]
    fn media_detail_is_playing_paused_or_nothing() {
        let d = |v: Value| describe("media", &map(v)).0.unwrap();
        assert_eq!(d(json!({"playing": true, "title": "x"})), "Playing");
        assert_eq!(d(json!({"playing": false, "title": "x"})), "Paused");
        assert_eq!(d(json!({"playing": false})), "Nothing playing");
    }
}
