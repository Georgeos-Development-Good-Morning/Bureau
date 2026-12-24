//! Montréal transit (STM): metro line status and next bus departures.
//!
//! Two STM endpoints, both needing the free API key from the STM developer portal:
//!
//! - service status ("etatservice"): JSON, one entry per alert, used for the metro lines;
//! - trip updates: GTFS-realtime (protobuf), the whole bus network's predictions. It is large,
//!   so it is fetched here on the computer and boiled down to the few stops in the config before
//!   anything goes to the board.
//!
//! The Python companion needs an optional package for the second one; this one reads protobuf
//! itself (`gtfs.rs`), so bus departures need nothing extra.
//!
//! A feed that has stopped updating never turns into "nothing is coming": a cached reading
//! counts down and is dropped after three minutes (the board then hides the departures), and a
//! feed whose own timestamp is older than that is refused as a failure.
//!
//! The key goes in a header, never in the address, and never in a log line. A 401 or 403 stops
//! all calls until the companion restarts (one log line).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bureau_core::feed::Payload;
use bureau_core::secrets::Token;
use bureau_core::text::{printable, scrub, strip_html};
use bureau_core::throttle::WarnBudget;
use serde::Deserialize;
use serde_json::Value;

use crate::gtfs::{FeedMessage, read_feed};
use crate::lenient::{self, Loose};
use crate::transit::{
    AppStop, Departure, MAX_DEPARTURES, MAX_MINUTES, MAX_TEXT, METRO_LINES, TransitRead,
    board_label, board_route, departure_json, line_json,
};
use crate::web::{Backoff, Clock, Trouble, WebError, WebGet};
use bureau_core::config::transit::StmSection;

pub const STATUS_URL: &str = "https://api.stm.info/pub/od/i3/v2/messages/etatservice";
pub const TRIPS_URL: &str = "https://api.stm.info/pub/od/gtfs-rt/ic/v2/tripUpdates";

/// Metro status changes rarely.
const STATUS_PERIOD_S: f64 = 300.0;
/// A metro status older than this missed its turn (the feed reads once a minute): only then does
/// its age count.
const STATUS_LATE_S: f64 = STATUS_PERIOD_S + 60.0;
/// Keep showing the last good metro status this long.
const LINES_STALE_S: f64 = 30.0 * 60.0;
/// Bus predictions go stale fast.
const DEPARTURES_STALE_S: f64 = 3.0 * 60.0;
const RETRY_FIRST_S: f64 = 60.0;
const RETRY_CAP_S: f64 = 15.0 * 60.0;
/// The status reply is a few hundred KB at most (Python's cap was 4 MiB).
pub const MAX_STATUS: usize = 1024 * 1024;
/// The whole bus network's trip updates: a few MB. Python's cap was 32 MiB; what is kept of it is
/// only the configured stops (`gtfs::read_feed`), and the entities are counted.
pub const MAX_TRIPS: usize = 8 * 1024 * 1024;
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone)]
pub struct StmConfig {
    pub api_key: Token,
    pub metro: bool,
    /// `stop` is the code on the bus stop sign, e.g. "52552"; `route` the bus number (empty =
    /// every bus there); `label` what the board shows (empty = "#52552").
    pub stops: Vec<AppStop>,
}

impl Default for StmConfig {
    fn default() -> Self {
        Self {
            api_key: Token::new(""),
            metro: true,
            stops: Vec::new(),
        }
    }
}

impl StmConfig {
    /// `[transit]` as `config::transit` read it, with its key (from the keychain or the
    /// environment). A missing key is said in `notes`.
    pub fn from_section(section: StmSection, key: Token, notes: &mut Vec<String>) -> Self {
        if key.is_empty() {
            notes.push("[transit] is set but there is no STM key; save one on the Keys & tokens page of Bureau's settings, or set $BUREAU_STM_KEY".into());
        }
        Self {
            api_key: key,
            metro: section.metro,
            stops: section.stops,
        }
    }
}

// ---- parsing -----------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Normal,
    Alert(String),
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StmLine {
    pub id: String,
    pub status: Status,
}

/// STM's service-status JSON, read as far as it is used (`lenient`).
#[derive(Debug, Default, Deserialize)]
pub struct StatusReply {
    #[serde(default, deserialize_with = "lenient::list")]
    alerts: Vec<Option<StmAlert>>,
}

#[derive(Debug, Default, Deserialize)]
struct StmAlert {
    #[serde(default, deserialize_with = "lenient::list")]
    informed_entities: Vec<Option<Entity>>,
    #[serde(default, deserialize_with = "lenient::list")]
    description_texts: Vec<Option<Translation>>,
    #[serde(default, deserialize_with = "lenient::list")]
    header_texts: Vec<Option<Translation>>,
}

#[derive(Debug, Default, Deserialize)]
struct Entity {
    #[serde(default)]
    route_short_name: Loose,
}

/// One of STM's `{"language": .., "text": ..}` entries.
#[derive(Debug, Default, Deserialize)]
struct Translation {
    #[serde(default)]
    language: Loose,
    #[serde(default)]
    text: Loose,
}

/// The English text from STM's `[{"language": .., "text": ..}]` lists (the board is in English),
/// or the French when there is none, without markup.
fn text(entries: &[Option<Translation>]) -> String {
    let mut by_lang = std::collections::HashMap::new();
    for e in entries.iter().flatten() {
        if let (Some(l), Some(t)) = (e.language.as_str(), e.text.as_str()) {
            by_lang.insert(l, t);
        }
    }
    let raw = ["en", "fr"]
        .iter()
        .filter_map(|l| by_lang.get(l).copied())
        .find(|t| !t.is_empty())
        .unwrap_or("");
    strip_html(raw, MAX_TEXT)
}

fn is_normal(text: &str) -> bool {
    let t = text.to_lowercase();
    t.starts_with("normal m") || t.starts_with("service normal")
}

/// The service-status JSON -> one entry per metro line: normal, alert (with text) or unknown.
pub fn parse_status(data: &StatusReply) -> Vec<StmLine> {
    let mut found: std::collections::HashMap<String, Status> = std::collections::HashMap::new();
    for alert in data.alerts.iter().flatten() {
        // A line-wide message names exactly one thing: the line. Messages about a stop or a bus
        // route that also mention a number are skipped.
        let [Some(entity)] = alert.informed_entities.as_slice() else {
            continue;
        };
        let line = entity.route_short_name.text();
        if !METRO_LINES.contains(&line.as_str()) {
            continue;
        }
        let mut body = text(&alert.description_texts);
        if body.is_empty() {
            body = text(&alert.header_texts);
        }
        if body.is_empty() {
            continue;
        }
        if is_normal(&body) {
            found.entry(line).or_insert(Status::Normal);
        } else if !matches!(found.get(&line), Some(Status::Alert(_))) {
            // the first disruption stays
            found.insert(line, Status::Alert(body));
        }
    }
    METRO_LINES
        .iter()
        .map(|l| StmLine {
            id: (*l).into(),
            status: found.remove(*l).unwrap_or(Status::Unknown),
        })
        .collect()
}

fn status_json(l: &StmLine) -> Value {
    match &l.status {
        Status::Normal => line_json(&l.id, "normal", None),
        Status::Alert(text) => line_json(&l.id, "alert", Some(text)),
        Status::Unknown => line_json(&l.id, "unknown", None),
    }
}

/// A GTFS-realtime feed -> upcoming departures at the configured stops: whole minutes from `now`,
/// soonest first, three at most; a row with none says so (empty `minutes`).
pub fn parse_departures(feed: &FeedMessage, stops: &[AppStop], now: f64) -> Vec<Departure> {
    let wanted: Vec<&str> = stops.iter().map(|s| s.stop.as_str()).collect();
    let mut times: std::collections::HashMap<(&str, &str), Vec<i64>> =
        std::collections::HashMap::new();
    for update in feed.entity.iter().filter_map(|e| e.trip_update.as_ref()) {
        let route = update
            .trip
            .as_ref()
            .and_then(|t| t.route_id.as_deref())
            .unwrap_or("");
        for stu in &update.stop_time_update {
            let stop = stu.stop_id.as_deref().unwrap_or("");
            if !wanted.contains(&stop) {
                continue;
            }
            let when = stu.when();
            let minutes = ((when as f64 - now) / 60.0).floor() as i64;
            if when != 0 && (0..=99).contains(&minutes) {
                times.entry((stop, route)).or_default().push(minutes);
            }
        }
    }
    let mut rows = Vec::new();
    for s in stops {
        let routes: Vec<&str> = if s.route.is_empty() {
            let mut r: Vec<&str> = times
                .keys()
                .filter(|(stop, _)| *stop == s.stop)
                .map(|(_, route)| *route)
                .collect();
            r.sort_unstable();
            r
        } else {
            vec![s.route.as_str()]
        };
        for route in routes {
            let mut minutes = times
                .get(&(s.stop.as_str(), route))
                .cloned()
                .unwrap_or_default();
            minutes.sort_unstable();
            minutes.truncate(MAX_MINUTES);
            rows.push(Departure {
                route: board_route(route),
                label: board_label(&if s.label.is_empty() {
                    format!("#{}", s.stop)
                } else {
                    s.label.clone()
                }),
                minutes,
            });
        }
    }
    rows.truncate(MAX_DEPARTURES);
    rows
}

// ---- the source --------------------------------------------------------------------------------

struct Inner {
    lines: Vec<StmLine>,
    /// When the last good status was read.
    lines_at: Option<f64>,
    departures: Vec<Departure>,
    departures_at: Option<f64>,
    status_backoff: Backoff,
    trips_backoff: Backoff,
    disabled: bool,
    trouble: Trouble,
}

struct Failure {
    text: String,
    rejected: bool,
}

pub struct StmTransit {
    cfg: StmConfig,
    web: Arc<dyn WebGet>,
    clock: Arc<dyn Clock>,
    warn: WarnBudget,
    inner: Mutex<Inner>,
}

impl StmTransit {
    pub fn new(cfg: StmConfig, web: Arc<dyn WebGet>, clock: Arc<dyn Clock>) -> Self {
        Self {
            cfg,
            web,
            clock,
            warn: WarnBudget::default(),
            inner: Mutex::new(Inner {
                lines: Vec::new(),
                lines_at: None,
                departures: Vec::new(),
                departures_at: None,
                status_backoff: Backoff::new(STATUS_PERIOD_S, RETRY_FIRST_S, RETRY_CAP_S),
                trips_backoff: Backoff::new(0.0, RETRY_FIRST_S, RETRY_CAP_S),
                disabled: false,
                trouble: Trouble::new("the key was refused; off until the companion restarts"),
            }),
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wants_buses(&self) -> bool {
        !self.cfg.api_key.is_empty() && !self.cfg.stops.is_empty()
    }

    fn get(&self, url: &str, max_bytes: usize) -> Result<Vec<u8>, Failure> {
        // The key travels in a header, never in the address, so it can't end up in a log line.
        let headers = [("apiKey", self.cfg.api_key.expose())];
        self.web
            .get(url, &headers, max_bytes, REQUEST_TIMEOUT)
            .map_err(|e: WebError| Failure {
                rejected: e.is_rejection(),
                text: printable(&scrub(&e.to_string(), &[self.cfg.api_key.expose()]), 160),
            })
    }

    fn fetch_status(&self) -> Result<Vec<StmLine>, Failure> {
        let body = self.get(STATUS_URL, MAX_STATUS)?;
        let data: StatusReply = lenient::from_slice(&body).map_err(|e| Failure {
            text: format!("the reply is not JSON ({})", printable(&e.to_string(), 80)),
            rejected: false,
        })?;
        Ok(parse_status(&data))
    }

    fn fetch_departures(&self, now: f64) -> Result<Vec<Departure>, Failure> {
        let body = self.get(TRIPS_URL, MAX_TRIPS)?;
        let refuse = |text: String| Failure {
            text,
            rejected: false,
        };
        // An empty body is a server that said nothing, not "nothing is coming".
        if body.is_empty() {
            return Err(refuse("the reply is empty".into()));
        }
        let feed = read_feed(&body, &|stop| self.cfg.stops.iter().any(|s| s.stop == stop))
            .map_err(|e| refuse(e.to_string()))?;
        // A feed that doesn't say when it was made, or that stopped updating, would read as
        // "nothing is coming": refuse it instead.
        let Some(made) = feed
            .header
            .as_ref()
            .and_then(|h| h.timestamp)
            .filter(|t| *t > 0)
        else {
            return Err(refuse("the trip updates carry no time".into()));
        };
        let age = now - made as f64;
        if age > DEPARTURES_STALE_S {
            return Err(refuse(format!(
                "the trip updates are {} min old",
                (age / 60.0) as u64
            )));
        }
        // One from the future would never grow stale. A clock a little off is fine.
        if age < -DEPARTURES_STALE_S {
            return Err(refuse(format!(
                "the trip updates are dated {} min in the future (or this computer's clock is behind)",
                (-age / 60.0) as u64
            )));
        }
        Ok(parse_departures(&feed, &self.cfg.stops, now))
    }

    /// A failed part: back off (or, for a refused key, stop for good) and say so once.
    fn failed(&self, what: &str, f: Failure, buses: bool, mono: f64) {
        let mut inner = self.inner();
        let part = if buses { "departures" } else { "status" };
        if f.rejected {
            inner.trouble.refused();
            if !inner.disabled {
                inner.disabled = true;
                tracing::warn!(
                    "STM refused the key ({}); transit stays off until the companion restarts",
                    f.text
                );
            }
            return;
        }
        let delay = if buses {
            inner.trips_backoff.failure(mono)
        } else {
            inner.status_backoff.failure(mono)
        };
        inner.trouble.failing(
            part,
            &format!("{what}: {} (next try in {} s)", f.text, delay as u64),
        );
        drop(inner);
        self.warn.warn_from(
            "the STM service",
            format_args!(
                "STM {what} failed: {}; retrying in {}s",
                f.text, delay as u64
            ),
        );
    }
}

impl TransitRead for StmTransit {
    fn available(&self) -> bool {
        let c = &self.cfg;
        !c.api_key.is_empty() && (c.metro || !c.stops.is_empty())
    }

    fn read(&self) -> Payload {
        let (now, mono) = (self.clock.now(), self.clock.mono());
        if self.available() {
            if self.cfg.metro {
                let ready = {
                    let i = self.inner();
                    !i.disabled && i.status_backoff.ready(mono)
                };
                if ready {
                    match self.fetch_status() {
                        Ok(lines) => {
                            let mut i = self.inner();
                            i.lines = lines;
                            i.lines_at = Some(now);
                            i.status_backoff.success(mono);
                            i.trouble.worked("status");
                        }
                        Err(f) => self.failed("service status", f, false, mono),
                    }
                }
            }
            if self.wants_buses() {
                let ready = {
                    let i = self.inner();
                    !i.disabled && i.trips_backoff.ready(mono)
                };
                if ready {
                    match self.fetch_departures(now) {
                        Ok(rows) => {
                            let mut i = self.inner();
                            i.departures = rows;
                            i.departures_at = Some(now);
                            i.trips_backoff.success(mono);
                            i.trouble.worked("departures");
                        }
                        Err(f) => self.failed("departures", f, true, mono),
                    }
                }
            }
        }
        self.remembered()
    }

    fn remembered(&self) -> Payload {
        let now = self.clock.now();
        let mut payload = Payload::new();
        if !self.available() {
            return payload;
        }
        // What the board is told as `age_s`. The buses' own age whenever there are any: the board
        // greys them by it, and the metro status is asked for five times less often, so its age
        // would call buses read a moment ago old. With the metro alone, its age once it is late.
        let mut age = 0.0_f64;
        if self.cfg.metro {
            let i = self.inner();
            if let Some(at) = i.lines_at
                && !i.lines.is_empty()
                && now - at <= LINES_STALE_S
            {
                payload.insert(
                    "lines".into(),
                    i.lines.iter().map(status_json).collect::<Vec<_>>().into(),
                );
                if now - at > STATUS_LATE_S {
                    age = now - at;
                }
            }
        }
        if self.wants_buses() {
            let i = self.inner();
            if let Some(at) = i.departures_at
                && now - at <= DEPARTURES_STALE_S
            {
                // a cached copy is counted down, a minute at a time
                let gone = ((now - at) / 60.0).floor() as i64;
                let rows: Vec<Value> = i
                    .departures
                    .iter()
                    .map(|d| {
                        departure_json(&Departure {
                            route: d.route.clone(),
                            label: d.label.clone(),
                            minutes: d
                                .minutes
                                .iter()
                                .map(|m| m - gone)
                                .filter(|m| *m >= 0)
                                .collect(),
                        })
                    })
                    .collect();
                payload.insert("departures".into(), rows.into());
                age = now - at;
            }
        }
        if !payload.is_empty() && age >= 1.0 {
            payload.insert("age_s".into(), (age as u64).into());
        }
        payload
    }

    fn trouble(&self) -> Option<String> {
        self.inner().trouble.text()
    }
}

#[cfg(test)]
mod tests;
