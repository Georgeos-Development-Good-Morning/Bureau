//! Transit departures from the Transit app's API (transitapp.com), on a small call budget
//! (transit_app.py). Another source for the board's Transit tab, for people with a Transit API
//! key instead of an STM one. A free key comes with a monthly quota (1,500 calls), far too few
//! to ask once a minute, so this source spends calls carefully:
//!
//! - one `stop_departures` call covers every configured stop (the API takes up to 100);
//! - each call asks for up to 10 departures per route, and between calls the minutes are counted
//!   down from those departure times, which costs nothing;
//! - calls happen only inside the configured hours (weekday commutes, say), spread evenly over
//!   what is left of the month, and never more often than every `min_interval_s`;
//! - the count of calls this month, the last call and its departures are kept in
//!   `transit-app-state.json` next to config.toml, so a restart doesn't spend the budget again.
//!   The file is the one the Python companion keeps, in the same shape.
//!
//! The key goes in a header, never in the address, and never in a log line. A 401 or 403 means
//! the key is refused: the source stops asking until the companion restarts (one log line).
//!
//! The parsing and scheduling functions take plain data and do no I/O.

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bureau_core::atomic;
use bureau_core::feed::{Feed, Payload, Policy};
use bureau_core::secrets::Token;
use bureau_core::text::{printable, read_capped, scrub, strip_html};
use bureau_core::throttle::WarnBudget;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::lenient::{self, Loose, Obj};
use crate::localtime::Wall;
use crate::web::{Backoff, Clock, WebError, WebGet};

pub const API: &str = "https://external.transitapp.com/v4/public/";
pub const STATE_FILE: &str = "transit-app-state.json";
pub const METRO_LINES: [&str; 4] = ["1", "2", "4", "5"];
/// GTFS `route_type` of a subway.
const METRO_ROUTE_TYPE: f64 = 1.0;
/// Rows on the board.
pub const MAX_DEPARTURES: usize = 6;
/// Upcoming times per row.
pub const MAX_MINUTES: usize = 3;
pub const MAX_TEXT: usize = 120;
/// Departures asked for per route and direction (the API's maximum).
const PER_ROUTE: u32 = 10;
/// A reading older than this is dropped (its times are long gone).
const KEEP_S: f64 = 3.0 * 3600.0;
/// A row with nothing left is shown empty ("nothing coming") only this long.
const FRESH_S: f64 = 10.0 * 60.0;
/// Metro status from an older call isn't shown.
const LINES_STALE_S: f64 = 45.0 * 60.0;
const RETRY_FIRST_S: f64 = 60.0;
const RETRY_CAP_S: f64 = 15.0 * 60.0;
/// Departure times kept per row (an API reply holds a handful; this stops a bloated one from
/// filling the state file).
const MAX_TIMES: usize = 64;
/// Last second of year 9999.
const MAX_TIMESTAMP: f64 = 253_402_300_799.0;
/// The reply of one call (every configured stop, ten departures a route) is a few tens of KB;
/// this is far above that and far below anything that would hurt (Python's cap is 8 MiB).
pub const MAX_REPLY: usize = 1024 * 1024;
/// What the board keeps of a route name and of a label, in bytes (PROTOCOL.md `transit`).
pub const MAX_ROUTE_BYTES: usize = 7;
pub const MAX_LABEL_BYTES: usize = 39;
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// A state file bigger than this is not ours.
const MAX_STATE: u64 = 1024 * 1024;
const LOCK_WAIT: Duration = Duration::from_secs(2);
const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppStop {
    /// Transit's global stop id, e.g. "STM:12345".
    pub stop: String,
    /// Route short name; empty = every route at that stop, one row each.
    pub route: String,
    /// Shown on the board; empty = the stop's name.
    pub label: String,
}

impl AppStop {
    pub fn new(stop: &str, route: &str, label: &str) -> Self {
        Self {
            stop: stop.into(),
            route: route.into(),
            label: label.into(),
        }
    }
}

/// Days of the week and minutes after midnight, local time; `end` is after `start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// Bit 0 = Monday ... bit 6 = Sunday.
    pub days: u8,
    pub start: u32,
    pub end: u32,
}

impl Window {
    fn on(&self, weekday: u32) -> bool {
        self.days & (1 << weekday) != 0
    }
}

#[derive(Debug, Clone)]
pub struct TransitAppConfig {
    pub api_key: Token,
    pub stops: Vec<AppStop>,
    /// Empty = all day, every day.
    pub windows: Vec<Window>,
    pub monthly_calls: u64,
    /// Left unspent for lookups and retries.
    pub reserve: u64,
    pub min_interval_s: f64,
    pub metro: bool,
    /// Where the budget and the last reading are kept.
    pub state: Option<PathBuf>,
}

impl Default for TransitAppConfig {
    fn default() -> Self {
        Self {
            api_key: Token::new(""),
            stops: Vec::new(),
            windows: Vec::new(),
            monthly_calls: 1500,
            reserve: 50,
            min_interval_s: 180.0,
            metro: true,
            state: None,
        }
    }
}

/// A TOML value read as text, as Python's `str(x)` would for a scalar.
pub(crate) fn scalar_text(v: &toml::Value) -> Option<String> {
    match v {
        toml::Value::String(s) => Some(s.clone()),
        toml::Value::Integer(n) => Some(n.to_string()),
        toml::Value::Float(f) => Some(f.to_string()),
        toml::Value::Boolean(b) => Some(if *b { "True" } else { "False" }.to_string()),
        _ => None,
    }
}

/// `int(x)`: 1500, 1500.0 and "1500" all read as 1500.
fn lenient_int(v: &toml::Value) -> Option<i64> {
    match v {
        toml::Value::Integer(n) => Some(*n),
        toml::Value::Float(f) if f.is_finite() && f.abs() < 9e15 => Some(f.trunc() as i64),
        toml::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn lenient_float(v: &toml::Value) -> Option<f64> {
    match v {
        toml::Value::Integer(n) => Some(*n as f64),
        toml::Value::Float(f) if f.is_finite() => Some(*f),
        toml::Value::String(s) => s.trim().parse().ok().filter(|f: &f64| f.is_finite()),
        _ => None,
    }
}

/// `[[x.stops]]` tables of `stop`, `route`, `label`; one without a `stop` is left out (said in
/// `skipped`).
pub(crate) fn read_stops(
    table: &toml::Table,
    section: &str,
    skipped: &mut Vec<String>,
) -> Vec<AppStop> {
    let Some(toml::Value::Array(items)) = table.get("stops") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (n, item) in items.iter().enumerate() {
        let text = |t: &toml::Table, k: &str| t.get(k).and_then(scalar_text).unwrap_or_default();
        match item.as_table() {
            Some(t) if t.contains_key("stop") && !text(t, "stop").is_empty() => out.push(AppStop {
                stop: text(t, "stop"),
                route: text(t, "route"),
                label: text(t, "label"),
            }),
            _ => skipped.push(format!(
                "[{section}] stop {}: it has no `stop`; it is left out",
                n + 1
            )),
        }
    }
    out
}

impl TransitAppConfig {
    /// The `[transit_app]` section of config.toml (the key comes from the keychain, passed in),
    /// read as Python's config.py does. `Ok(None)`: no such section. `Err`: the section can't be
    /// used and the Transit app is off: wrong hours must never turn into "all day", which would
    /// spend the month's calls in a day. Problems that leave it usable go in `notes`.
    pub fn from_table(
        rest: &toml::Table,
        dir: &Path,
        key: Token,
        notes: &mut Vec<String>,
    ) -> Result<Option<Self>, String> {
        let Some(section) = rest.get("transit_app") else {
            return Ok(None);
        };
        let Some(t) = section.as_table() else {
            return Err("[transit_app] is not a table".into());
        };
        let hours: Vec<&toml::Value> = match t.get("hours") {
            None => Vec::new(),
            Some(toml::Value::Array(a)) => a.iter().collect(),
            Some(one) => vec![one],
        };
        let mut windows = Vec::new();
        for h in hours {
            let text = scalar_text(h).ok_or_else(|| "transit hours must be text".to_string())?;
            windows.push(parse_window(&text)?);
        }
        let defaults = Self::default();
        let number = |name: &str| -> Option<&toml::Value> { t.get(name) };
        let monthly_calls = match number("monthly_calls") {
            None => defaults.monthly_calls,
            Some(v) => lenient_int(v).map_or_else(
                || {
                    notes.push("[transit_app] monthly_calls is not a number; 1500 is used".into());
                    defaults.monthly_calls
                },
                |n| n.max(1) as u64,
            ),
        };
        let reserve = match number("reserve") {
            None => defaults.reserve,
            Some(v) => lenient_int(v).map_or_else(
                || {
                    notes.push("[transit_app] reserve is not a number; 50 is used".into());
                    defaults.reserve
                },
                |n| n.max(0) as u64,
            ),
        };
        let min_interval_s = match number("min_interval_s") {
            None => defaults.min_interval_s,
            Some(v) => lenient_float(v).map_or_else(
                || {
                    notes.push("[transit_app] min_interval_s is not a number; 180 is used".into());
                    defaults.min_interval_s
                },
                |n| n.max(60.0),
            ),
        };
        let metro = match t.get("metro") {
            None => true,
            Some(toml::Value::Boolean(b)) => *b,
            Some(toml::Value::Integer(n)) => *n != 0,
            Some(toml::Value::String(s)) => !s.is_empty(),
            Some(_) => true,
        };
        if key.is_empty() {
            notes.push("[transit_app] is set but there is no key; set $BUREAU_TRANSIT_KEY or store `transit-app-api-key` in the keychain".into());
        }
        Ok(Some(Self {
            api_key: key,
            stops: read_stops(t, "transit_app", notes),
            windows,
            monthly_calls,
            reserve,
            min_interval_s,
            metro,
            state: Some(dir.join(STATE_FILE)),
        }))
    }
}

// ---- the configured hours ----------------------------------------------------------------------

/// "mon-fri 06:30-09:30", "sat,sun 10:00-14:00" or "07:00-19:00" (every day).
pub fn parse_window(text: &str) -> Result<Window, String> {
    let shape = || format!("transit hours {text:?}: expected something like 'mon-fri 06:30-09:30'");
    let lower = text.to_lowercase();
    let t = lower.trim();
    let first_blank = t.find(char::is_whitespace);
    let (days_text, times) = match first_blank {
        Some(i)
            if i > 0
                && t[..i]
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == ',' || c == '-') =>
        {
            (&t[..i], t[i..].trim_start())
        }
        _ => ("mon-sun", t),
    };
    // H:MM-H:MM, spaces allowed around the dash
    fn clock(s: &str) -> Option<(u32, &str)> {
        let digits = |s: &str, max: usize| -> Option<(u32, usize)> {
            let n = s.bytes().take(max).take_while(u8::is_ascii_digit).count();
            (n > 0).then(|| (s[..n].parse().unwrap_or(0), n))
        };
        let (h, hn) = digits(s, 2)?;
        let rest = s[hn..].strip_prefix(':')?;
        let (m, mn) = digits(rest, 2)?;
        (mn == 2).then_some((h * 60 + m, &rest[mn..]))
    }
    let (start, rest) = clock(times).ok_or_else(shape)?;
    let rest = rest.trim_start().strip_prefix('-').ok_or_else(shape)?;
    let (end, rest) = clock(rest.trim_start()).ok_or_else(shape)?;
    if !rest.trim().is_empty() {
        return Err(shape());
    }
    let mut days = 0u8;
    for part in days_text.split(',') {
        let (a, b) = part.split_once('-').unwrap_or((part, ""));
        let index = |d: &str| DAYS.iter().position(|x| *x == d);
        let bad = || format!("transit hours {text:?}: days are mon, tue, wed, thu, fri, sat, sun");
        let i = index(a).ok_or_else(bad)?;
        let j = if b.is_empty() {
            i
        } else {
            index(b).ok_or_else(bad)?
        };
        let span: Vec<usize> = if i <= j {
            (i..=j).collect()
        } else {
            (i..7).chain(0..=j).collect()
        };
        for d in span {
            days |= 1 << d;
        }
    }
    if start >= end || end > 24 * 60 {
        return Err(format!(
            "transit hours {text:?}: the end must be after the start, on the same day"
        ));
    }
    Ok(Window { days, start, end })
}

pub fn in_window(windows: &[Window], when: &Wall) -> bool {
    windows.is_empty()
        || windows.iter().any(|w| {
            w.on(when.weekday) && w.start <= when.minute_of_day && when.minute_of_day < w.end
        })
}

/// Seconds inside the windows from `now` to the end of the month (local time).
pub fn window_seconds_left(windows: &[Window], now: &Wall) -> f64 {
    let first_next = now.next_month_start();
    if windows.is_empty() {
        return first_next - now.secs;
    }
    let mut total = 0.0;
    let mut day = now.day_start();
    while day < first_next {
        let weekday = Wall::from_secs(day).weekday;
        for w in windows.iter().filter(|w| w.on(weekday)) {
            let start = (day + f64::from(w.start) * 60.0).max(now.secs);
            let end = day + f64::from(w.end) * 60.0;
            if end > start {
                total += end - start;
            }
        }
        day += 86_400.0;
    }
    total
}

/// Seconds between calls that spreads what is left of the budget over the window time left this
/// month; None when the budget is spent.
pub fn interval(cfg: &TransitAppConfig, calls_used: u64, now: &Wall) -> Option<f64> {
    let left = i128::from(cfg.monthly_calls) - i128::from(cfg.reserve) - i128::from(calls_used);
    if left <= 0 {
        return None;
    }
    Some(
        cfg.min_interval_s
            .max(window_seconds_left(&cfg.windows, now) / left as f64),
    )
}

// ---- parsing -----------------------------------------------------------------------------------

/// One configured stop and route with its next departures as UNIX times, soonest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub route: String,
    pub label: String,
    pub times: Vec<f64>,
}

/// A metro line: `text` is the alert, absent when the service is normal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub id: String,
    pub text: Option<String>,
}

/// A route name as the board takes it: printable characters only, at most `MAX_ROUTE_BYTES`.
pub(crate) fn board_route(text: &str) -> String {
    printable(text, MAX_ROUTE_BYTES)
}

/// A row's label as the board takes it: printable characters only, at most `MAX_LABEL_BYTES`.
pub(crate) fn board_label(text: &str) -> String {
    printable(text, MAX_LABEL_BYTES)
}

/// What a `stop_departures` reply says, read as far as it is used (`lenient`): the routes at
/// each stop, with their next departures and the alerts that came with them.
#[derive(Debug, Default, Deserialize)]
pub struct StopDepartures {
    #[serde(default, deserialize_with = "lenient::list")]
    route_departures: Vec<Option<RouteDeparture>>,
}

#[derive(Debug, Default, Deserialize)]
struct RouteDeparture {
    #[serde(default)]
    global_stop_id: Loose,
    #[serde(default)]
    route_short_name: Loose,
    #[serde(default)]
    route_type: Loose,
    #[serde(default, deserialize_with = "lenient::list")]
    merged_itineraries: Vec<Option<Itinerary>>,
    #[serde(default, deserialize_with = "lenient::list")]
    alerts: Vec<Option<Alert>>,
}

#[derive(Debug, Default, Deserialize)]
struct Itinerary {
    #[serde(default)]
    closest_stop: Obj<ClosestStop>,
    #[serde(default, deserialize_with = "lenient::list")]
    schedule_items: Vec<Option<ScheduleItem>>,
}

#[derive(Debug, Default, Deserialize)]
struct ClosestStop {
    #[serde(default)]
    stop_name: Loose,
}

#[derive(Debug, Default, Deserialize)]
struct ScheduleItem {
    #[serde(default)]
    departure_time: Loose,
    #[serde(default)]
    is_cancelled: Loose,
}

#[derive(Debug, Default, Deserialize)]
struct Alert {
    #[serde(default)]
    title: Loose,
    #[serde(default)]
    description: Loose,
    #[serde(default, deserialize_with = "lenient::list")]
    active_periods: Vec<Option<Period>>,
}

#[derive(Debug, Default, Deserialize)]
struct Period {
    #[serde(default)]
    start: Loose,
    #[serde(default)]
    end: Loose,
}

/// A finite UNIX time in 0..=year 9999.
fn in_range(f: f64) -> Option<f64> {
    (f.is_finite() && (0.0..=MAX_TIMESTAMP).contains(&f)).then_some(f)
}

fn timestamp(v: &Loose) -> Option<f64> {
    in_range(v.as_f64()?)
}

/// A time written in the state file (a number, or nothing).
fn state_time(v: Option<&Value>) -> Option<f64> {
    in_range(v?.as_f64()?)
}

fn clean(v: &Loose) -> String {
    v.as_str()
        .map_or_else(String::new, |s| strip_html(s, MAX_TEXT))
}

fn alert_active(alert: &Alert, now: f64) -> bool {
    if alert.active_periods.is_empty() {
        return true;
    }
    alert.active_periods.iter().flatten().any(|p| {
        // No bound (missing or null) is open; a bound that isn't a number is not a valid period.
        let bound = |v: &Loose| match v {
            Loose::Absent | Loose::Null => Some(None),
            v => v.as_f64().map(Some),
        };
        match (bound(&p.start), bound(&p.end)) {
            (Some(start), Some(end)) => {
                start.is_none_or(|s| s <= now) && end.is_none_or(|e| now < e)
            }
            _ => false,
        }
    })
}

/// A `stop_departures` reply -> one row per configured stop and route, with the departure times
/// themselves (UNIX seconds, soonest first) so they can be counted down later.
pub fn parse_departures(data: &StopDepartures, stops: &[AppStop], now: f64) -> Vec<Row> {
    let mut found: HashMap<(String, String), Vec<f64>> = HashMap::new();
    let mut names: HashMap<String, String> = HashMap::new();
    let mut order: HashMap<String, Vec<String>> = HashMap::new();
    for rd in data.route_departures.iter().flatten() {
        let (stop, route) = (rd.global_stop_id.text(), rd.route_short_name.text());
        if stop.is_empty() || route.is_empty() {
            continue;
        }
        let times = found.entry((stop.clone(), route.clone())).or_default();
        let routes = order.entry(stop.clone()).or_default();
        if !routes.contains(&route) {
            routes.push(route);
        }
        for mi in rd.merged_itineraries.iter().flatten() {
            if let Some(name) = mi
                .closest_stop
                .get()
                .map(|c| &c.stop_name)
                .filter(|n| n.truthy())
            {
                names.entry(stop.clone()).or_insert_with(|| name.text());
            }
            for item in mi.schedule_items.iter().flatten() {
                if item.is_cancelled.truthy() {
                    continue;
                }
                if let Some(when) = timestamp(&item.departure_time)
                    && now - 60.0 <= when
                    && when <= now + KEEP_S
                {
                    times.push(when);
                }
            }
        }
    }
    let mut rows = Vec::new();
    for s in stops {
        let wanted: Vec<String> = if s.route.is_empty() {
            order.get(&s.stop).cloned().unwrap_or_default()
        } else {
            vec![s.route.clone()]
        };
        for route in wanted {
            let mut times = found
                .get(&(s.stop.clone(), route.clone()))
                .cloned()
                .unwrap_or_default();
            times.sort_by(f64::total_cmp);
            times.dedup();
            times.truncate(MAX_TIMES);
            let label = if !s.label.is_empty() {
                s.label.clone()
            } else {
                names
                    .get(&s.stop)
                    .cloned()
                    .unwrap_or_else(|| s.stop.clone())
            };
            rows.push(Row {
                route: board_route(&route),
                label: board_label(&label),
                times,
            });
        }
    }
    rows.truncate(MAX_DEPARTURES);
    rows
}

/// Metro lines found in a `stop_departures` reply: alert (with its text) or normal. Only the
/// lines whose stations were asked about are known.
pub fn parse_lines(data: &StopDepartures, now: f64) -> Vec<Line> {
    let mut found: HashMap<String, Line> = HashMap::new();
    for rd in data.route_departures.iter().flatten() {
        if rd.route_type.as_f64() != Some(METRO_ROUTE_TYPE) {
            continue;
        }
        let id = rd.route_short_name.text();
        if !METRO_LINES.contains(&id.as_str()) {
            continue;
        }
        let text = rd
            .alerts
            .iter()
            .flatten()
            .filter(|a| alert_active(a, now))
            .map(|a| {
                let title = clean(&a.title);
                if title.is_empty() {
                    clean(&a.description)
                } else {
                    title
                }
            })
            .find(|t| !t.is_empty());
        match text {
            Some(text) => {
                found.insert(
                    id.clone(),
                    Line {
                        id,
                        text: Some(text),
                    },
                );
            }
            None => {
                found.entry(id.clone()).or_insert(Line { id, text: None });
            }
        }
    }
    METRO_LINES
        .iter()
        .filter_map(|l| found.remove(*l))
        .collect()
}

/// A row as the board gets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Departure {
    pub route: String,
    pub label: String,
    pub minutes: Vec<i64>,
}

/// Rows with absolute `times` -> the board's rows: up to 3 whole minutes from `now`. A row whose
/// known departures have all gone is left out once the reading is older than ten minutes: by
/// then an empty row would say "nothing coming" without knowing it.
pub fn countdown(rows: &[Row], now: f64, age: f64) -> Vec<Departure> {
    let mut out = Vec::new();
    for row in rows {
        let minutes: Vec<i64> = row
            .times
            .iter()
            .filter(|t| **t >= now)
            .map(|t| ((t - now) / 60.0).floor() as i64)
            .collect();
        if minutes.is_empty() && age > FRESH_S {
            continue;
        }
        out.push(Departure {
            route: row.route.clone(),
            label: row.label.clone(),
            minutes: minutes
                .into_iter()
                .filter(|m| *m <= 99)
                .take(MAX_MINUTES)
                .collect(),
        });
    }
    out
}

pub fn line_json(id: &str, status: &str, text: Option<&str>) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), id.into());
    m.insert("status".into(), status.into());
    if let Some(text) = text {
        m.insert("text".into(), text.into());
    }
    Value::Object(m)
}

pub fn departure_json(d: &Departure) -> Value {
    json!({"route": d.route, "label": d.label, "minutes": d.minutes})
}

// ---- the source --------------------------------------------------------------------------------

/// A source for the Transit tab: what the feed asks every minute.
pub trait TransitRead: Send + Sync {
    /// Whether this source has what it needs (a key, stops): else the board gets no `transit`.
    fn available(&self) -> bool;
    /// Blocking when a call is due. The `transit` payload, counted down from the last reading.
    fn read(&self) -> Payload;
}

/// Sends the source's reading every minute, changed or not: the board shows how old it is
/// (Transit greys out after 150 s). The source outlives this feed and a session (budget, backoff).
pub struct TransitFeed {
    source: Arc<dyn TransitRead>,
}

impl TransitFeed {
    pub fn new(source: Arc<dyn TransitRead>) -> Self {
        Self { source }
    }
}

/// feeds.py PROVIDER_TIMEOUT_S: a read has its own 20 s limit per request, this is for the feed.
const FEED_TIMEOUT: Duration = Duration::from_secs(90);

impl Feed for TransitFeed {
    fn name(&self) -> &'static str {
        "transit"
    }

    fn policy(&self) -> Policy {
        Policy {
            timeout: FEED_TIMEOUT,
            always: true,
            backoff: true,
            ..Policy::new(Duration::from_secs(60))
        }
    }

    fn capabilities(&self) -> Vec<&'static str> {
        if self.source.available() {
            vec!["transit"]
        } else {
            vec![]
        }
    }

    fn read(&mut self) -> Result<Option<Payload>, String> {
        Ok(Some(self.source.read()))
    }
}

struct Inner {
    month: String,
    calls: u64,
    last_call: f64,
    rows: Vec<Row>,
    lines: Vec<Line>,
    fetched_at: f64,
    backoff: Backoff,
    /// The key was refused: no more calls until the companion restarts.
    disabled: bool,
}

/// Holds the budget file's lock (a file of its own beside it) until dropped; with no state file
/// there is nothing to lock.
struct StateLock(#[allow(dead_code)] Option<File>);

fn lock_state(path: Option<&Path>) -> io::Result<StateLock> {
    let Some(path) = path else {
        return Ok(StateLock(None));
    };
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    let lock = path.with_file_name(name);
    if let Some(dir) = lock.parent() {
        std::fs::create_dir_all(dir)?;
    }
    atomic::refuse_link(&lock)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("invalid Transit budget lock"));
    }
    let deadline = std::time::Instant::now() + LOCK_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(StateLock(Some(file))),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "the Transit budget file is busy",
                ));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

/// Why a refresh gave nothing.
struct Failure {
    text: String,
    rejected: bool,
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self {
            text: format!("the budget file: {}", e.kind()),
            rejected: false,
        }
    }
}

pub struct TransitApp {
    cfg: TransitAppConfig,
    web: Arc<dyn WebGet>,
    clock: Arc<dyn Clock>,
    warn: WarnBudget,
    inner: Mutex<Inner>,
}

impl TransitApp {
    pub fn new(cfg: TransitAppConfig, web: Arc<dyn WebGet>, clock: Arc<dyn Clock>) -> Self {
        let app = Self {
            cfg,
            web,
            clock,
            warn: WarnBudget::default(),
            inner: Mutex::new(Inner {
                month: String::new(),
                calls: 0,
                last_call: 0.0,
                rows: Vec::new(),
                lines: Vec::new(),
                fetched_at: 0.0,
                backoff: Backoff::new(0.0, RETRY_FIRST_S, RETRY_CAP_S),
                disabled: false,
            }),
        };
        match lock_state(app.cfg.state.as_deref()) {
            Ok(_held) => app.load(&mut app.inner()),
            Err(e) => tracing::debug!("transit budget not read: {}", e.kind()),
        }
        app
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn calls_this_month(&self) -> u64 {
        let wall = self.wall(self.clock.now());
        let inner = self.inner();
        if inner.month == wall.month_key() {
            inner.calls
        } else {
            0
        }
    }

    fn wall(&self, ts: f64) -> Wall {
        Wall::at(ts, &self.clock.zone())
    }

    /// The budget and the last reading, from the file beside config.toml. What isn't valid is
    /// ignored; a file that can't be read at all leaves things as they are.
    fn load(&self, inner: &mut Inner) {
        let Some(path) = &self.cfg.state else { return };
        if atomic::refuse_link(path).is_err() {
            return;
        }
        let Some(text) = read_capped(path, MAX_STATE) else {
            if path.exists() {
                self.warn_from_state("saved state is unreadable");
                self.assume_spent(inner);
            }
            return;
        };
        let Ok(Value::Object(s)) = serde_json::from_str::<Value>(&text) else {
            self.warn_from_state("saved state is invalid");
            self.assume_spent(inner);
            return;
        };
        let mut unreadable_budget = false;
        if let (Some(Value::String(month)), Some(calls)) =
            (s.get("month"), s.get("calls").and_then(Value::as_u64))
        {
            inner.month.clone_from(month);
            inner.calls = calls;
        } else {
            self.warn_from_state("saved state has no valid month and call count");
            unreadable_budget = true;
        }
        // Nothing was fetched or called in the future: a clock that was wrong when the file was
        // written (or a file that isn't ours) must not hold calls back, or keep old departures
        // looking fresh.
        let now = self.clock.now();
        let (last_call, fetched_at) = (
            state_time(s.get("last_call")).unwrap_or(0.0),
            state_time(s.get("fetched_at")).unwrap_or(0.0),
        );
        // Written back below when it changed, or the next read of the file would clamp it to the
        // later "now" again and the call would never fall due.
        let from_the_future = last_call > now || fetched_at > now;
        inner.last_call = last_call.min(now);
        inner.fetched_at = fetched_at.min(now);
        let fetched = inner.fetched_at;
        inner.rows = match s.get("rows") {
            Some(Value::Array(rows)) => rows
                .iter()
                .take(MAX_DEPARTURES)
                .filter_map(|row| {
                    let (route, label) = (
                        board_route(row.get("route")?.as_str()?),
                        board_label(row.get("label")?.as_str()?),
                    );
                    let times = match row.get("times") {
                        Some(Value::Array(t)) => t
                            .iter()
                            .filter_map(|t| state_time(Some(t)))
                            .filter(|t| fetched - 60.0 <= *t && *t <= fetched + KEEP_S)
                            .take(MAX_TIMES)
                            .collect(),
                        _ => Vec::new(),
                    };
                    Some(Row {
                        route,
                        label,
                        times,
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        inner.lines = match s.get("lines") {
            Some(Value::Array(lines)) => lines
                .iter()
                .take(METRO_LINES.len())
                .filter_map(|l| {
                    let id = l.get("id")?.as_str()?;
                    if !METRO_LINES.contains(&id) {
                        return None;
                    }
                    let text = match l.get("status")?.as_str()? {
                        // Python wrote `text` for an alert only if it was a string; an alert
                        // without one is kept as an alert with empty text.
                        "alert" => Some(l.get("text").and_then(Value::as_str).map_or_else(
                            String::new,
                            |t| {
                                printable(
                                    &t.chars().take(MAX_TEXT).collect::<String>(),
                                    4 * MAX_TEXT,
                                )
                            },
                        )),
                        "normal" => None,
                        _ => return None,
                    };
                    Some(Line {
                        id: id.into(),
                        text,
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        if unreadable_budget {
            self.assume_spent(inner);
        } else if from_the_future {
            let _ = self.save(inner);
        }
    }

    /// A state file that is there but whose budget can't be read: a file that is not ours, or
    /// damaged. Starting from zero calls would let it be used to overspend the month's quota, and
    /// refusing until it is "rewritten" would never end (a refused source never saves). So the
    /// month is counted as spent, the file is rewritten that way, and calls resume next month
    /// (or at once if the person deletes the file).
    fn assume_spent(&self, inner: &mut Inner) {
        inner.month = self.wall(self.clock.now()).month_key();
        inner.calls = self.cfg.monthly_calls;
        let _ = self.save(inner);
    }

    fn warn_from_state(&self, what: &str) {
        let name = self
            .cfg
            .state
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        self.warn.warn_from(
            "the Transit state file",
            format_args!(
                "transit: {what} in {name}; this month's calls are counted as spent (delete the file to start again)"
            ),
        );
    }

    fn save(&self, inner: &Inner) -> io::Result<()> {
        let Some(path) = &self.cfg.state else {
            return Ok(());
        };
        atomic::refuse_link(path)?;
        let num = |f: f64| Value::from(f); // finite by construction
        let rows: Vec<Value> = inner
            .rows
            .iter()
            .map(|r| json!({"route": r.route, "label": r.label, "times": r.times.iter().map(|t| num(*t)).collect::<Vec<_>>()}))
            .collect();
        let lines: Vec<Value> = inner
            .lines
            .iter()
            .map(|l| {
                line_json(
                    &l.id,
                    if l.text.is_some() { "alert" } else { "normal" },
                    l.text.as_deref(),
                )
            })
            .collect();
        let mut data = Map::new();
        data.insert("month".into(), inner.month.clone().into());
        data.insert("calls".into(), inner.calls.into());
        data.insert("last_call".into(), num(inner.last_call));
        data.insert("fetched_at".into(), num(inner.fetched_at));
        data.insert("rows".into(), rows.into());
        data.insert("lines".into(), lines.into());
        atomic::write(path, Value::Object(data).to_string().as_bytes())
    }

    fn count_call(&self, inner: &mut Inner, now: f64) {
        let month = self.wall(now).month_key();
        if month != inner.month {
            inner.month = month;
            inner.calls = 0;
        }
        inner.calls += 1;
        inner.last_call = now;
    }

    /// Is a call due: inside the hours, with budget left, and long enough since the last one.
    fn due(&self, inner: &Inner, now: f64) -> bool {
        let wall = self.wall(now);
        if !in_window(&self.cfg.windows, &wall) {
            return false;
        }
        let calls = if wall.month_key() == inner.month {
            inner.calls
        } else {
            0
        };
        interval(&self.cfg, calls, &wall).is_some_and(|every| now - inner.last_call >= every)
    }

    /// Spends one call from the month's budget, if one is due (checked again under the file's
    /// lock, with what another process wrote meanwhile). The call is counted whether it works
    /// or not. Returns the time of the reservation.
    fn reserve(&self, now: f64) -> Result<Option<f64>, Failure> {
        if !self.due(&self.inner(), now) {
            return Ok(None);
        }
        let _held = lock_state(self.cfg.state.as_deref())?;
        let mut inner = self.inner();
        self.load(&mut inner);
        let now = self.clock.now();
        if !self.due(&inner, now) {
            return Ok(None);
        }
        self.count_call(&mut inner, now);
        self.save(&inner)?;
        Ok(Some(now))
    }

    fn request(
        &self,
        endpoint: &str,
        params: &[(&str, String)],
    ) -> Result<StopDepartures, Failure> {
        let body = self.request_body(endpoint, params)?;
        lenient::from_slice(&body).map_err(|e| Failure {
            text: format!("the reply is not JSON ({})", printable(&e.to_string(), 80)),
            rejected: false,
        })
    }

    /// One GET of the API: the reply's body.
    fn request_body(
        &self,
        endpoint: &str,
        params: &[(&str, String)],
    ) -> Result<Vec<u8>, Failure> {
        let query: Vec<String> = params
            .iter()
            .map(|(k, v)| format!("{}={}", urlencode(k), urlencode(v)))
            .collect();
        let url = format!("{API}{endpoint}?{}", query.join("&"));
        // The key travels in a header, never in the address, so it can't end up in a log line.
        let headers = [
            ("apiKey", self.cfg.api_key.expose()),
            ("Accept-Language", "en"),
        ];
        self.web
            .get(&url, &headers, MAX_REPLY, REQUEST_TIMEOUT)
            .map_err(|e| Failure {
                rejected: e.is_rejection(),
                text: self.safe(&e),
            })
    }

    /// One API call that is not a scheduled refresh (`bureau transit-find`): counted against the
    /// month's budget whether it works or not, and refused when the month's calls are spent.
    /// The reply as JSON.
    pub fn get(&self, endpoint: &str, params: &[(&str, String)]) -> Result<Value, String> {
        {
            let _held = lock_state(self.cfg.state.as_deref()).map_err(|e| Failure::from(e).text)?;
            let mut inner = self.inner();
            self.load(&mut inner);
            let now = self.clock.now();
            let wall = self.wall(now);
            let used = if inner.month == wall.month_key() {
                inner.calls
            } else {
                0
            };
            if used >= self.cfg.monthly_calls {
                return Err("Transit monthly budget exhausted".into());
            }
            self.count_call(&mut inner, now);
            self.save(&inner).map_err(|e| Failure::from(e).text)?;
        }
        let body = self.request_body(endpoint, params).map_err(|f| f.text)?;
        serde_json::from_slice(&body)
            .map_err(|e| format!("the reply is not JSON ({})", printable(&e.to_string(), 80)))
    }

    fn safe(&self, e: &WebError) -> String {
        printable(&scrub(&e.to_string(), &[self.cfg.api_key.expose()]), 160)
    }

    fn refresh(&self, now: f64) -> Result<(), Failure> {
        let Some(now) = self.reserve(now)? else {
            return Ok(());
        };
        let mut ids: Vec<&str> = Vec::new();
        for s in &self.cfg.stops {
            if !ids.contains(&s.stop.as_str()) {
                ids.push(&s.stop);
            }
        }
        let data = self.request(
            "stop_departures",
            &[
                ("global_stop_ids", ids.join(",")),
                ("max_num_departures", PER_ROUTE.to_string()),
                ("remove_cancelled", "true".into()),
                ("exclude_terminal_arrivals", "true".into()),
            ],
        )?;
        let rows = parse_departures(&data, &self.cfg.stops, now);
        let lines = if self.cfg.metro {
            parse_lines(&data, now)
        } else {
            Vec::new()
        };
        let _held = lock_state(self.cfg.state.as_deref())?;
        let mut inner = self.inner();
        // Keep reservations made while the request was on its way.
        self.load(&mut inner);
        if now >= inner.fetched_at {
            inner.rows = rows;
            inner.lines = lines;
            inner.fetched_at = now;
            self.save(&inner)?;
        }
        inner.backoff.success(self.clock.mono());
        Ok(())
    }
}

impl TransitRead for TransitApp {
    fn available(&self) -> bool {
        !self.cfg.api_key.is_empty() && !self.cfg.stops.is_empty()
    }

    fn read(&self) -> Payload {
        let now = self.clock.now();
        let (usable, mono) = {
            let inner = self.inner();
            (
                self.available() && !inner.disabled && inner.backoff.ready(self.clock.mono()),
                self.clock.mono(),
            )
        };
        if usable && let Err(f) = self.refresh(now) {
            let mut inner = self.inner();
            if f.rejected {
                if !inner.disabled {
                    inner.disabled = true;
                    tracing::warn!(
                        "Transit refused the key ({}); departures stay off until the companion restarts",
                        f.text
                    );
                }
            } else {
                let delay = inner.backoff.failure(mono);
                drop(inner);
                self.warn.warn_from(
                    "the Transit service",
                    format_args!(
                        "Transit departures failed: {}; retrying in {}s at the earliest",
                        f.text, delay as u64
                    ),
                );
            }
        }
        let inner = self.inner();
        // After the refresh, which stamps its reading with a later time than `now` above.
        let now = self.clock.now();
        let age = now - inner.fetched_at;
        let mut payload = Payload::new();
        // A reading from the future (the clock was set back) is of unknown age: stale.
        if age < 0.0 {
            return payload;
        }
        if !inner.lines.is_empty() && age <= LINES_STALE_S {
            let lines: Vec<Value> = inner
                .lines
                .iter()
                .map(|l| {
                    line_json(
                        &l.id,
                        if l.text.is_some() { "alert" } else { "normal" },
                        l.text.as_deref(),
                    )
                })
                .collect();
            payload.insert("lines".into(), lines.into());
        }
        let rows = if age <= KEEP_S {
            countdown(&inner.rows, now, age)
        } else {
            Vec::new()
        };
        if !rows.is_empty() {
            payload.insert(
                "departures".into(),
                rows.iter().map(departure_json).collect::<Vec<_>>().into(),
            );
        }
        payload
    }
}

/// A stop `bureau transit-find` found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundStop {
    /// What goes in config.toml (`stop = "..."`).
    pub id: String,
    pub name: String,
    pub code: String,
    pub metres: i64,
    pub routes: Vec<String>,
}

/// A JSON scalar that is "true" as Python reads it, as text: a non-empty string, or a number
/// other than 0.
fn truthy_text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) if n.as_f64().is_some_and(|f| f != 0.0) => Some(n.to_string()),
        Value::Bool(true) => Some("True".into()),
        _ => None,
    }
}

/// Stops near a place with the routes at each: two calls (`nearby_stops`, then one
/// `stop_departures` for all of them). For `bureau transit-find`. Text from the API is cleaned
/// before it can reach the terminal.
pub fn find_stops(
    source: &TransitApp,
    lat: f64,
    lon: f64,
    radius: u32,
) -> Result<Vec<FoundStop>, String> {
    let data = source.get(
        "nearby_stops",
        &[
            ("lat", format!("{lat:?}")),
            ("lon", format!("{lon:?}")),
            ("max_distance", radius.min(1500).to_string()),
        ],
    )?;
    let stops: Vec<&Map<String, Value>> = data
        .get("stops")
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_object)
        .filter(|s| truthy_text(s.get("global_stop_id")).is_some())
        .take(20)
        .collect();
    if stops.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = stops
        .iter()
        .filter_map(|s| truthy_text(s.get("global_stop_id")))
        .collect();
    let deps = source.get(
        "stop_departures",
        &[
            ("global_stop_ids", ids.join(",")),
            ("max_num_departures", "1".into()),
        ],
    )?;
    let mut routes: HashMap<String, Vec<String>> = HashMap::new();
    for rd in deps
        .get("route_departures")
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_object)
    {
        if let Some(name) = truthy_text(rd.get("route_short_name")) {
            let stop = match rd.get("global_stop_id") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => "None".into(),
                Some(other) => other.to_string(),
            };
            routes.entry(stop).or_default().push(printable(&name, 32));
        }
    }
    let text = |v: Option<&Value>, max: usize| match v {
        Some(Value::String(s)) => printable(s, max),
        Some(Value::Null) | None => String::new(),
        Some(other) => printable(&other.to_string(), max),
    };
    Ok(stops
        .iter()
        .zip(ids)
        .map(|(s, id)| FoundStop {
            name: text(s.get("stop_name"), 120),
            code: truthy_text(s.get("stop_code"))
                .map(|c| printable(&c, 32))
                .unwrap_or_default(),
            metres: match s.get("distance") {
                Some(Value::Number(n)) => n.as_f64().map_or(0, |f| f.trunc() as i64),
                Some(Value::String(t)) => t.trim().parse::<f64>().map_or(0, |f| f.trunc() as i64),
                _ => 0,
            },
            routes: routes.get(&id).cloned().unwrap_or_default(),
            id: printable(&id, 120),
        })
        .collect())
}

/// Python's `urllib.parse.quote_plus`: letters, digits and `_.-~` as they are, a space as `+`,
/// everything else as %XX of its UTF-8 bytes.
pub(crate) fn urlencode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests;
