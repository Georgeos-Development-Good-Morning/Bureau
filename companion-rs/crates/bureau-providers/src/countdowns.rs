//! Countdowns: days until upcoming events, from calendar feeds and the config.
//!
//! Events come from two places:
//!
//! - ICS feeds (the "secret address in iCal format" of a Google calendar, an iCloud public
//!   calendar, an Outlook ICS link...), fetched every half hour;
//! - dates written straight into config.toml.
//!
//! Only what a countdown needs is read from a feed: each event's title and start date. Yearly
//! repeats (birthdays) roll forward to their next date; other repeating events count once, from
//! their first date.
//!
//! The parsing functions take plain text and do no I/O, so tests can feed them samples; the
//! fetching is a `WebGet`, and "today" comes from a `Clock`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bureau_core::board_slots;
use bureau_core::feed::{Feed, Payload, Policy, Reading, Round};
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};
use serde_json::{Value, json};

use crate::uptime::redact_url;
use crate::web::{Backoff, Clock, Failure, Tries, WebGet};

/// Rows on the board.
pub const MAX_EVENTS: usize = 6;
pub const FETCH_PERIOD_S: f64 = 30.0 * 60.0;
/// First retry after a failed fetch, doubling...
pub const RETRY_S: f64 = 60.0;
/// ...up to the normal period.
pub const RETRY_CAP_S: f64 = FETCH_PERIOD_S;
/// Nothing the companion fetches is legitimately bigger.
pub const MAX_BYTES: usize = 10 * 1024 * 1024;
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(20);
/// Every reading is sent, changed or not.
pub const PERIOD: Duration = Duration::from_secs(600);
/// Each request has its own 20 s limit; this is for several feeds in a row.
const FEED_TIMEOUT: Duration = Duration::from_secs(90);
pub use bureau_core::config::countdowns::DEFAULT_DAYS;

// ---- config --------------------------------------------------------------------------------------

/// What `[countdowns]` says (`Config::countdowns`).
pub use bureau_core::config::countdowns::CountdownsSection as CountdownConfig;

// ---- ICS -----------------------------------------------------------------------------------------

/// An ICS text value: `\,` is `,`, `\n` a line break; whitespace runs collapse to one space.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(next) = chars.next()
        {
            out.push(if matches!(next, 'n' | 'N') {
                '\n'
            } else {
                next
            });
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `20261215` (all digits) as a date.
fn ymd(s: &str) -> Option<Date> {
    if s.len() != 8 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s[r].parse::<i16>().ok();
    Date::new(
        n(0..4)?,
        i8::try_from(n(4..6)?).ok()?,
        i8::try_from(n(6..8)?).ok()?,
    )
    .ok()
}

/// DTSTART -> the local calendar date the event starts on. `tzid` is the line's `TZID=` parameter.
fn start_date(tzid: Option<&str>, value: &str, zone: &TimeZone) -> Option<Date> {
    let value = value.trim();
    if value.chars().count() == 8 {
        // all-day: 20261215
        return ymd(value);
    }
    let utc = value.ends_with('Z');
    let kept: String = value.trim_end_matches('Z').chars().take(15).collect();
    let (day, time) = kept.split_once('T').filter(|_| kept.len() == 15)?;
    if time.len() != 6 || !time.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let date = ymd(day)?;
    let part = |r: std::ops::Range<usize>| time[r].parse::<i8>().ok();
    let clock = Time::new(part(0..2)?, part(2..4)?, part(4..6)?, 0).ok()?;
    let when: DateTime = date.to_datetime(clock);
    let to_local = |from: &TimeZone| -> Option<Date> {
        let ts = from.to_timestamp(when).ok()?;
        Some(zone.to_datetime(ts).date())
    };
    if utc {
        return to_local(&TimeZone::UTC);
    }
    if let Some(tz) = tzid
        && let Ok(named) = TimeZone::get(tz)
        && let Some(local) = to_local(&named)
    {
        return Some(local);
    }
    Some(when.date()) // unknown zone: treat as local time
}

/// The next date of a yearly event that began on `start`, from `today` on; None when its `rule`
/// (an RRULE in upper case) has ended: past its `UNTIL`, or its `COUNT` used up. One on 29 February
/// falls on 1 March in a common year.
fn next_yearly(
    start: Date,
    all_day: bool,
    today: Date,
    rule: &str,
    zone: &TimeZone,
) -> Option<Date> {
    let part = |name: &str| {
        rule.split(';')
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| k.trim() == name)
            .map(|(_, v)| v.trim())
    };
    let number = |name: &str| part(name)?.parse::<i32>().ok().filter(|n| *n > 0);
    let every = number("INTERVAL").unwrap_or(1);
    // Some feeds give an all-day event an UNTIL in UTC, meaning the day it names: midnight there is
    // the day before here, west of it.
    let until = part("UNTIL").and_then(|v| {
        let v = if all_day { v.get(..8)? } else { v };
        start_date(None, v, zone)
    });
    let nth = |n: i32| {
        let years = n.checked_mul(every)?;
        let year = i16::try_from(i32::from(start.year()).checked_add(years)?).ok()?;
        let same_day = start.with().year(year).build();
        same_day.or_else(|_| Date::new(year, 3, 1)).ok()
    };
    // The last one not after this year; when that has been, the one after it.
    let n = (i32::from(today.year()) - i32::from(start.year())).max(0) / every;
    (n..=n + 1)
        .filter(|n| number("COUNT").is_none_or(|count| *n < count))
        .filter_map(nth)
        .find(|d| *d >= today)
        .filter(|d| until.is_none_or(|last| *d <= last))
}

/// Whether a reply is a calendar at all: a sign-in or error page can come with a 200 too.
fn is_calendar(body: &str) -> bool {
    const BEGIN: &str = "BEGIN:VCALENDAR";
    body.trim_start_matches('\u{feff}')
        .trim_start()
        .get(..BEGIN.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(BEGIN))
}

struct Event {
    title: Option<String>,
    start: Option<Date>,
    /// Its start is a date without a time.
    all_day: bool,
    rrule: String,
    status: String,
    /// How deep in a part of the event (an alarm, `BEGIN:VALARM`): its lines are not the event's.
    inner: u32,
}

/// The events of an ICS text, one logical (unfolded) line at a time.
struct IcsReader<'a> {
    today: Date,
    zone: &'a TimeZone,
    events: Vec<(String, Date)>,
    current: Option<Event>,
}

impl IcsReader<'_> {
    fn line(&mut self, line: &str) {
        let (today, zone) = (self.today, self.zone);
        if line == "BEGIN:VEVENT" {
            self.current = Some(Event {
                title: None,
                start: None,
                all_day: false,
                rrule: String::new(),
                status: String::new(),
                inner: 0,
            });
        } else if line == "END:VEVENT" {
            if let Some(ev) = self.current.take()
                && let Some(mut start) = ev.start
                && ev.status != "CANCELLED"
            {
                if ev.rrule.contains("FREQ=YEARLY")
                    && start < today
                    && let Some(next) = next_yearly(start, ev.all_day, today, &ev.rrule, zone)
                {
                    start = next;
                }
                if start >= today {
                    let title = ev.title.filter(|t| !t.is_empty());
                    self.events
                        .push((title.unwrap_or_else(|| "?".into()), start));
                }
            }
        } else if let Some(ev) = self.current.as_mut()
            && let Some((head, value)) = line.split_once(':')
        {
            match head {
                "BEGIN" => ev.inner += 1,
                "END" => ev.inner = ev.inner.saturating_sub(1),
                _ => {}
            }
            if ev.inner > 0 {
                return;
            }
            let mut parts = head.split(';');
            let name = parts.next().unwrap_or("").to_uppercase();
            let tzid = parts
                .filter_map(|p| p.split_once('='))
                .rfind(|(k, _)| *k == "TZID")
                .map(|(_, v)| v);
            match name.as_str() {
                "SUMMARY" => ev.title = Some(unescape(value)),
                "DTSTART" => {
                    ev.start = start_date(tzid, value, zone);
                    ev.all_day = !value.contains('T');
                }
                "RRULE" => ev.rrule = value.to_uppercase(),
                "STATUS" => ev.status = value.trim().to_uppercase(),
                _ => {}
            }
        }
    }
}

/// ICS text -> (title, next date) for every event that has one today or later. `zone` is the
/// local time zone (what a time in UTC or in another zone is turned into a date in).
///
/// A long line is folded onto following lines that start with a space or tab. The text is read
/// once, a physical line at a time, holding only the logical line being put together (appending
/// to the last line again and again would copy it every time, and a hostile feed of a few MB of
/// folded lines, or of newlines, must not cost more than the feed's size).
pub fn parse_ics(text: &str, today: Date, zone: &TimeZone) -> Vec<(String, Date)> {
    let mut reader = IcsReader {
        today,
        zone,
        events: Vec::new(),
        current: None,
    };
    let mut pending: Option<String> = None;
    // CRLF, LF and a lone CR all end a line.
    let physical = text
        .split('\n')
        .flat_map(|chunk| chunk.strip_suffix('\r').unwrap_or(chunk).split('\r'));
    for raw in physical {
        match (raw.strip_prefix([' ', '\t']), pending.as_mut()) {
            (Some(more), Some(line)) => line.push_str(more),
            _ => {
                if let Some(done) = pending.replace(raw.to_string()) {
                    reader.line(&done);
                }
            }
        }
    }
    if let Some(done) = pending {
        reader.line(&done);
    }
    reader.events
}

/// The rows of the message: soonest first, within the look-ahead window, at most what the board
/// shows.
pub fn upcoming(events: &[(String, Date)], today: Date, days: i64) -> Vec<Value> {
    let limit = Span::new()
        .try_days(days)
        .ok()
        .and_then(|span| today.checked_add(span).ok())
        .unwrap_or(if days < 0 { Date::MIN } else { Date::MAX });
    let mut sorted: Vec<&(String, Date)> = events.iter().collect();
    sorted.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
    let mut seen: HashSet<(&str, Date)> = HashSet::new();
    let mut rows = Vec::new();
    for (title, when) in sorted {
        if !(today <= *when && *when <= limit) || !seen.insert((title.as_str(), *when)) {
            continue;
        }
        let ahead = (*when - today).get_days();
        rows.push(json!({
            "title": board_slots::fit_printable(title, board_slots::COUNTDOWN_TITLE),
            "days": ahead,
            "date": when.to_string(),
        }));
    }
    rows.truncate(MAX_EVENTS);
    rows
}

// ---- the source ----------------------------------------------------------------------------------

struct Calendar {
    url: String,
    backoff: Backoff,
    events: Vec<(String, Date)>,
}

pub struct Countdowns {
    config: CountdownConfig,
    web: Arc<dyn WebGet>,
    clock: Arc<dyn Clock>,
    /// One cache and one retry timer per feed: a broken feed keeps its last good events and
    /// doesn't throw away the others'. Every feed starts "due", so the first read fetches
    /// straight away.
    calendars: Mutex<Vec<Calendar>>,
    tries: Mutex<Tries>,
}

impl Countdowns {
    pub fn new(config: CountdownConfig, web: Arc<dyn WebGet>, clock: Arc<dyn Clock>) -> Self {
        let mut seen = HashSet::new();
        let calendars = config
            .urls
            .iter()
            .filter(|u| seen.insert(u.as_str()))
            .map(|url| Calendar {
                url: url.clone(),
                backoff: Backoff::new(FETCH_PERIOD_S, RETRY_S, RETRY_CAP_S),
                events: Vec::new(),
            })
            .collect();
        Self {
            config,
            web,
            clock,
            calendars: Mutex::new(calendars),
            // Never refused as a whole: each calendar's address is its own key (`fetch`).
            tries: Mutex::new(Tries::new("Calendars", "the calendars were refused")),
        }
    }

    /// `countdowns` when there is a feed or a date to show; else nothing (the board hides the tab).
    pub fn capabilities(&self) -> Vec<&'static str> {
        if self.config.urls.is_empty() && self.config.events.is_empty() {
            Vec::new()
        } else {
            vec!["countdowns"]
        }
    }

    /// A calendar its server refuses is failing like any other: the others still count.
    fn fetch(&self, url: &str) -> Result<String, Failure> {
        let url = match url.get(..9) {
            Some(head) if head.eq_ignore_ascii_case("webcal://") => {
                format!("https://{}", &url[9..])
            }
            _ => url.to_string(),
        };
        let body = self
            .web
            .get(&url, &[], MAX_BYTES, FETCH_TIMEOUT)
            // Never the address (a secret): the service's status or ours.
            .map_err(|e| Failure {
                refused: false,
                ..Failure::of(&e, &[&url])
            })?;
        let body = String::from_utf8_lossy(&body).into_owned();
        if !is_calendar(&body) {
            return Err(Failure::new("the answer is not a calendar"));
        }
        Ok(body)
    }

    fn tries(&self) -> std::sync::MutexGuard<'_, Tries> {
        self.tries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Why a calendar could not be fetched on its last try (the events it had are still shown).
    pub fn failing(&self) -> Option<String> {
        self.tries().text()
    }

    /// Blocking (network, every half hour per feed). The `countdowns` payload for today.
    pub fn read(&self) -> Payload {
        let zone = self.clock.zone();
        let now = Timestamp::from_second(self.clock.now().floor() as i64)
            .unwrap_or(Timestamp::UNIX_EPOCH);
        self.read_on(zone.to_datetime(now).date())
    }

    pub fn read_on(&self, today: Date) -> Payload {
        let zone = self.clock.zone();
        let calendars = || self.calendars.lock().unwrap_or_else(|e| e.into_inner());
        let mono = self.clock.mono();
        let due: Vec<(usize, String)> = {
            let tries = self.tries();
            calendars()
                .iter()
                .enumerate()
                .filter(|(_, cal)| tries.due(&cal.backoff, mono))
                .map(|(n, cal)| (n, cal.url.clone()))
                .collect()
        };
        for (n, url) in due {
            // network, 404, not a calendar: keep what we had. No lock is held across the request.
            let read = self.fetch(&url).map(|body| parse_ics(&body, today, &zone));
            let mut tries = self.tries();
            let mut cals = calendars();
            let cal = &mut cals[n];
            // The part's name is only logged (the trouble is its text): the address is a secret,
            // only its host goes in the log.
            let part = format!("calendar feed {} ({})", n + 1, redact_url(&url));
            if let Some(events) = tries.settle(&part, &mut cal.backoff, self.clock.mono(), read) {
                cal.events = events;
            }
        }
        self.remembered_on(today)
    }

    // Recompute dates at least every PERIOD, but wake sooner for an individual feed's retry.
    fn next_round(&self) -> Duration {
        if self.tries().is_refused() {
            return PERIOD;
        }
        let now = self.clock.mono();
        let calendars = self.calendars.lock().unwrap_or_else(|e| e.into_inner());
        let wait = calendars
            .iter()
            .map(|cal| cal.backoff.wait_seconds(now))
            .fold(PERIOD.as_secs_f64(), f64::min);
        Duration::from_secs_f64(wait).max(Duration::from_millis(1))
    }

    /// The `countdowns` payload for today from the calendars as last read: no call.
    pub fn remembered(&self) -> Payload {
        let zone = self.clock.zone();
        let now = Timestamp::from_second(self.clock.now().floor() as i64)
            .unwrap_or(Timestamp::UNIX_EPOCH);
        self.remembered_on(zone.to_datetime(now).date())
    }

    fn remembered_on(&self, today: Date) -> Payload {
        let mut events: Vec<(String, Date)> = Vec::new();
        let calendars = self.calendars.lock().unwrap_or_else(|e| e.into_inner());
        for cal in calendars.iter() {
            events.extend(cal.events.iter().cloned());
        }
        drop(calendars);
        events.extend(self.config.events.iter().cloned());
        let mut payload = Payload::new();
        payload.insert(
            "events".into(),
            Value::Array(upcoming(&events, today, self.config.days)),
        );
        payload
    }
}

/// Sends at least every 10 minutes and wakes sooner when a calendar is due for retry.
pub struct CountdownsFeed {
    source: Arc<Countdowns>,
}

impl CountdownsFeed {
    pub fn new(source: Arc<Countdowns>) -> Self {
        Self { source }
    }
}

impl Feed for CountdownsFeed {
    fn name(&self) -> &'static str {
        "countdowns"
    }

    fn label(&self) -> &'static str {
        "Countdowns"
    }

    fn policy(&self) -> Policy {
        Policy {
            timeout: FEED_TIMEOUT,
            always: true,
            internet: true,
            ..Policy::new(PERIOD)
        }
    }

    fn capabilities(&self) -> Vec<&'static str> {
        self.source.capabilities()
    }

    fn round(&mut self, _round: &Round) -> Result<Reading, String> {
        Ok(Reading {
            message: Some(self.source.read()),
            next: Some(self.source.next_round()),
            trouble: self.source.failing(),
            ..Reading::default()
        })
    }

    fn remembered(&mut self, _last: &Payload) -> Payload {
        self.source.remembered()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::WebError;
    use crate::web::fakes::{FakeClock, FakeWeb};

    fn d(y: i16, m: i8, day: i8) -> Date {
        Date::constant(y, m, day)
    }

    const TODAY: Date = Date::constant(2026, 11, 23);

    const ICS: &str = "BEGIN:VCALENDAR\r
VERSION:2.0\r
BEGIN:VEVENT\r
SUMMARY:Client launch\\, phase 2\r
DTSTART;VALUE=DATE:20261215\r
END:VEVENT\r
BEGIN:VEVENT\r
SUMMARY:A very long title that is folded across\r
  two lines\r
DTSTART:20261124T150000Z\r
END:VEVENT\r
BEGIN:VEVENT\r
SUMMARY:Mum's birthday\r
DTSTART;VALUE=DATE:19600105\r
RRULE:FREQ=YEARLY\r
END:VEVENT\r
BEGIN:VEVENT\r
SUMMARY:Old meeting\r
DTSTART;TZID=America/Toronto:20260110T090000\r
END:VEVENT\r
BEGIN:VEVENT\r
SUMMARY:Weekly standup\r
DTSTART;TZID=America/Toronto:20250106T090000\r
RRULE:FREQ=WEEKLY;BYDAY=MO\r
END:VEVENT\r
BEGIN:VEVENT\r
SUMMARY:Cancelled thing\r
DTSTART;VALUE=DATE:20261201\r
STATUS:CANCELLED\r
END:VEVENT\r
BEGIN:VEVENT\r
SUMMARY:Today's deadline\r
DTSTART;VALUE=DATE:20261123\r
END:VEVENT\r
END:VCALENDAR\r
";

    fn parse(text: &str, today: Date) -> Vec<(String, Date)> {
        parse_ics(text, today, &TimeZone::UTC)
    }

    #[test]
    fn ics_events() {
        let events: std::collections::HashMap<_, _> = parse(ICS, TODAY).into_iter().collect();
        assert_eq!(
            events["Client launch, phase 2"],
            d(2026, 12, 15),
            "escaped comma"
        );
        assert!(
            events.contains_key("A very long title that is folded across two lines"),
            "folded line: {events:?}"
        );
        assert_eq!(
            events["Mum's birthday"],
            d(2027, 1, 5),
            "yearly: the next one"
        );
        assert_eq!(events["Today's deadline"], TODAY);
        assert!(!events.contains_key("Old meeting") && !events.contains_key("Weekly standup"));
        assert!(!events.contains_key("Cancelled thing"));
        assert!(parse("not a calendar", TODAY).is_empty());
    }

    #[test]
    fn an_alarm_inside_an_event_does_not_rename_or_move_it() {
        let text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Dentist\r\n\
            DTSTART;VALUE=DATE:20261201\r\nBEGIN:VALARM\r\nACTION:EMAIL\r\n\
            SUMMARY:Alarm notification\r\nDTSTART;VALUE=DATE:20270101\r\nEND:VALARM\r\n\
            STATUS:CONFIRMED\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert_eq!(parse(text, TODAY), [("Dentist".into(), d(2026, 12, 1))]);
        // What follows the alarm is the event's again; an alarm never closed ends with its event.
        let gone = text.replace("CONFIRMED", "CANCELLED");
        assert!(parse(&gone, TODAY).is_empty());
        let open = format!(
            "{}{}",
            text.replace("END:VALARM\r\n", "")
                .replace("END:VCALENDAR\r\n", ""),
            text.replace("Dentist", "Second")
        );
        assert_eq!(parse(&open, TODAY).len(), 2);
    }

    #[test]
    fn an_all_day_events_utc_until_is_the_day_it_names() {
        let new_york = TimeZone::get("America/New_York").unwrap();
        let on = |start: &str| {
            let text = format!(
                "BEGIN:VEVENT\nSUMMARY:x\nDTSTART{start}\nRRULE:FREQ=YEARLY;UNTIL=20270105T000000Z\nEND:VEVENT\n"
            );
            parse_ics(&text, d(2026, 11, 23), &new_york).pop()
        };
        assert_eq!(
            on(";VALUE=DATE:20200105"),
            Some(("x".into(), d(2027, 1, 5)))
        );
        // At 10:00 that day it is over: UNTIL was 19:00 the evening before.
        assert_eq!(on(":20200105T100000"), None);
    }

    #[test]
    fn a_yearly_event_ends_and_skips_years_as_its_rule_says() {
        let on = |start: &str, rule: &str| {
            let text = format!(
                "BEGIN:VEVENT\nSUMMARY:x\nDTSTART;VALUE=DATE:{start}\nRRULE:FREQ=YEARLY{rule}\nEND:VEVENT\n"
            );
            parse(&text, TODAY).first().map(|(_, when)| *when)
        };
        // TODAY is 2026-11-23.
        assert_eq!(on("20200105", ""), Some(d(2027, 1, 5)));
        assert_eq!(on("20200105", ";UNTIL=20270105"), Some(d(2027, 1, 5)));
        assert_eq!(on("20200105", ";UNTIL=20270104"), None);
        assert_eq!(on("20200105", ";UNTIL=20260105T000000Z"), None);
        assert_eq!(on("20200105", ";COUNT=8"), Some(d(2027, 1, 5)));
        assert_eq!(on("20200105", ";COUNT=7"), None);
        assert_eq!(on("20201201", ";INTERVAL=2"), Some(d(2026, 12, 1)));
        assert_eq!(on("20200105", ";INTERVAL=2"), Some(d(2028, 1, 5)));
        assert_eq!(on("20210105", ";INTERVAL=2;COUNT=3"), None);
        // Nonsense is no rule: every year, for ever.
        assert_eq!(
            on("20200105", ";INTERVAL=0;COUNT=x;UNTIL=soon"),
            Some(d(2027, 1, 5))
        );
        assert_eq!(on("20200229", ""), Some(d(2027, 3, 1)));
    }

    #[test]
    fn upcoming_sorts_limits_and_counts_days() {
        let mut events = parse(ICS, TODAY);
        events.push(("Far away".into(), d(2028, 1, 1)));
        events.push(("Today's deadline".into(), TODAY));
        let rows = upcoming(&events, TODAY, 90);
        let got: Vec<(String, i64)> = rows
            .iter()
            .map(|r| {
                (
                    r["title"].as_str().unwrap()[..12].to_string(),
                    r["days"].as_i64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("Today's dead".to_string(), 0),
                ("A very long ".to_string(), 1),
                ("Client launc".to_string(), 22),
                ("Mum's birthd".to_string(), 43),
            ]
        );
        assert_eq!(rows[2]["date"], json!("2026-12-15"));
        let many: Vec<_> = (0..20)
            .map(|i| {
                (
                    format!("e{i}"),
                    TODAY.checked_add(Span::new().days(i)).unwrap(),
                )
            })
            .collect();
        assert_eq!(upcoming(&many, TODAY, 90).len(), 6);
        // a window of 30 days, an empty one, and one too large to add
        assert_eq!(upcoming(&many, TODAY, 3).len(), 4);
        assert!(upcoming(&many, TODAY, -1).is_empty());
        assert_eq!(upcoming(&many, TODAY, i64::MAX).len(), 6);
        // long titles are fitted to the board's slot: bytes, at a whole character
        let long = vec![("é".repeat(100), TODAY)];
        assert_eq!(
            upcoming(&long, TODAY, 1)[0]["title"].as_str().unwrap(),
            "é".repeat(31)
        );
        let ascii = vec![("x".repeat(100), TODAY)];
        assert_eq!(
            upcoming(&ascii, TODAY, 1)[0]["title"]
                .as_str()
                .unwrap()
                .len(),
            board_slots::COUNTDOWN_TITLE
        );
    }

    #[test]
    fn times_become_the_local_date() {
        let toronto = TimeZone::get("America/Toronto").unwrap();
        let ics = |start: &str| format!("BEGIN:VEVENT\nSUMMARY:x\nDTSTART{start}\nEND:VEVENT\n");
        let at = |start: &str, zone: &TimeZone| {
            parse_ics(&ics(start), d(2026, 1, 1), zone)
                .first()
                .map(|e| e.1)
        };
        // 02:00 UTC on the 25th is still the 24th in Toronto
        assert_eq!(at(":20261125T020000Z", &toronto), Some(d(2026, 11, 24)));
        assert_eq!(
            at(":20261125T020000Z", &TimeZone::UTC),
            Some(d(2026, 11, 25))
        );
        // 23:30 in Toronto on the 24th is the 25th in UTC
        assert_eq!(
            at(";TZID=America/Toronto:20261124T233000", &TimeZone::UTC),
            Some(d(2026, 11, 25))
        );
        // an unknown zone name is read as local time; so is a time with none
        assert_eq!(
            at(";TZID=Mars/Olympus:20261124T233000", &TimeZone::UTC),
            Some(d(2026, 11, 24))
        );
        assert_eq!(at(":20261124T233000", &toronto), Some(d(2026, 11, 24)));
        // not a date at all
        assert_eq!(at(":soon", &TimeZone::UTC), None);
        assert_eq!(at(":20261301", &TimeZone::UTC), None);
        assert_eq!(at(":20261124T2500", &TimeZone::UTC), None);
    }

    #[test]
    fn a_yearly_event_on_29_february_lands_on_1_march_in_a_common_year() {
        let leap = "BEGIN:VEVENT\nSUMMARY:Leap\nDTSTART;VALUE=DATE:20000229\nRRULE:FREQ=YEARLY\nEND:VEVENT\n";
        assert_eq!(
            parse(leap, d(2026, 11, 23)),
            [("Leap".to_string(), d(2027, 3, 1))]
        );
        assert_eq!(
            parse(leap, d(2026, 1, 10)),
            [("Leap".to_string(), d(2026, 3, 1))]
        );
        assert_eq!(
            parse(leap, d(2028, 1, 10)),
            [("Leap".to_string(), d(2028, 2, 29))]
        );
        // this year's date has passed and next year has no 29 February
        assert_eq!(
            parse(leap, d(2028, 3, 10)),
            [("Leap".to_string(), d(2029, 3, 1))]
        );
        // on that 1 March it is today, and after it the next one may be a real 29 February
        assert_eq!(
            parse(leap, d(2027, 3, 1)),
            [("Leap".to_string(), d(2027, 3, 1))]
        );
        assert_eq!(
            parse(leap, d(2027, 3, 2)),
            [("Leap".to_string(), d(2028, 2, 29))]
        );
        // a yearly date later this year stays this year's
        let birthday = "BEGIN:VEVENT\nSUMMARY:B\nDTSTART;VALUE=DATE:19800601\nRRULE:FREQ=YEARLY;INTERVAL=1\nEND:VEVENT\n";
        assert_eq!(
            parse(birthday, d(2026, 3, 1)),
            [("B".to_string(), d(2026, 6, 1))]
        );
    }

    #[test]
    fn an_event_without_a_summary_is_a_question_mark() {
        let ics = "BEGIN:VEVENT\nDTSTART;VALUE=DATE:20261224\nEND:VEVENT\nBEGIN:VEVENT\nSUMMARY:\nDTSTART;VALUE=DATE:20261225\nEND:VEVENT\n";
        assert_eq!(
            parse(ics, TODAY),
            [
                ("?".to_string(), d(2026, 12, 24)),
                ("?".to_string(), d(2026, 12, 25))
            ]
        );
    }

    #[test]
    fn unfolding_is_linear_and_still_joins_folded_lines() {
        // 400,000 folded lines (1.2 MB, under the 10 MB download cap)
        let text = format!("BEGIN:VCALENDAR\nX-A:{}", "\n a".repeat(400_000));
        let started = std::time::Instant::now();
        parse(&text, d(2026, 1, 1));
        assert!(started.elapsed() < Duration::from_secs(5));
        let folded = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Lau\r\n nch\r\n\t day\r\n\
                      DTSTART;VALUE=DATE:20270310\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert_eq!(
            parse(folded, d(2027, 1, 1)),
            [("Launch day".to_string(), d(2027, 3, 10))]
        );
    }

    fn source(
        urls: &[&str],
        events: Vec<(String, Date)>,
    ) -> (Countdowns, Arc<FakeWeb>, Arc<FakeClock>) {
        let (web, clock) = (FakeWeb::new(), FakeClock::at(0.0));
        let config = CountdownConfig {
            urls: urls.iter().map(|u| u.to_string()).collect(),
            events,
            days: 90,
        };
        (
            Countdowns::new(config, web.clone(), clock.clone()),
            web,
            clock,
        )
    }

    fn titles(p: &Payload) -> Vec<String> {
        p["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["title"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn the_feed_merges_calendars_and_config_dates_and_keeps_the_last_good_copy() {
        let (c, web, clock) = source(
            &["https://x/cal.ics"],
            vec![("Invoice due".into(), d(2026, 11, 30))],
        );
        web.always(Ok(ICS.as_bytes().to_vec()));
        let first = titles(&c.read_on(TODAY));
        assert_eq!(first[0], "Today's deadline");
        assert!(first.contains(&"Invoice due".to_string()));
        // a feed that fails keeps the last good copy
        web.always(Err(WebError::Failed("offline".into())));
        clock.advance(31.0 * 60.0);
        assert_eq!(titles(&c.read_on(TODAY)), first);
        assert_eq!(c.capabilities(), vec!["countdowns"]);
    }

    #[test]
    fn no_feed_and_no_date_means_no_capability() {
        let (none, ..) = source(&[], vec![]);
        assert!(none.capabilities().is_empty());
        let (dates, ..) = source(&[], vec![("x".into(), TODAY)]);
        assert_eq!(dates.capabilities(), vec!["countdowns"]);
        let (feed, ..) = source(&["https://x/a.ics"], vec![]);
        assert_eq!(feed.capabilities(), vec!["countdowns"]);
        assert!(
            CountdownsFeed::new(Arc::new(none))
                .capabilities()
                .is_empty()
        );
    }

    #[test]
    fn a_feed_is_fetched_on_the_first_read_whatever_the_uptime() {
        // Regression: the cache started at "fetched at monotonic 0.0", so a machine
        // booted less than 30 minutes ago showed no calendar events for half an hour.
        for boot in [0.0, 5.0, 1799.0, 1.0e6] {
            let (c, web, clock) = source(&["https://x/cal.ics"], vec![]);
            *clock.mono.lock().unwrap() = boot;
            web.always(Ok(ICS.as_bytes().to_vec()));
            assert!(titles(&c.read_on(TODAY)).contains(&"Today's deadline".to_string()));
            assert_eq!(web.urls(), ["https://x/cal.ics"]);
            c.read_on(TODAY); // cached: no second fetch
            assert_eq!(web.calls(), 1);
            clock.advance(30.0 * 60.0 + 1.0);
            c.read_on(TODAY);
            assert_eq!(web.calls(), 2);
        }
    }

    #[test]
    fn the_runner_wakes_for_the_earliest_calendar_retry() {
        let (c, web, clock) = source(&["https://a.example/", "https://b.example/"], vec![]);
        let mut feed = CountdownsFeed::new(Arc::new(c));
        let mut next = || feed.round(&Round::default()).unwrap().next.unwrap();
        web.queue(Err(WebError::Status(503)));
        web.queue(Ok(ICS.as_bytes().to_vec()));
        assert_eq!(next(), Duration::from_secs(60));
        clock.advance(59.0);
        assert_eq!(next(), Duration::from_secs(1));
        assert_eq!(web.calls(), 2);
        clock.advance(1.0);
        web.queue(Err(WebError::Status(503)));
        assert_eq!(next(), Duration::from_secs(120));
        clock.advance(120.0);
        web.queue(Ok(ICS.as_bytes().to_vec()));
        assert_eq!(next(), PERIOD);
        assert_eq!(web.calls(), 4);
    }

    #[test]
    fn feeds_fail_independently_with_backoff() {
        let secret = "https://calendar.google.com/calendar/ical/me%40x/private-abc123/basic.ics";
        let good = "https://good.example/cal.ics";
        let (c, web, clock) = source(&[secret, good], vec![]);
        let private = ICS.replace("Today's deadline", "Private thing");
        web.queue(Ok(private.into_bytes()));
        web.queue(Ok(ICS.as_bytes().to_vec()));
        let first: HashSet<_> = titles(&c.read_on(TODAY)).into_iter().collect();
        assert!(first.contains("Private thing") && first.contains("Today's deadline"));
        // 31 minutes on, the secret feed fails (the good one is fetched again: it answers)
        clock.advance(31.0 * 60.0);
        web.queue(Err(WebError::Failed("down".into())));
        web.queue(Ok(ICS.as_bytes().to_vec()));
        let now: HashSet<_> = titles(&c.read_on(TODAY)).into_iter().collect();
        assert!(now.contains("Private thing"), "last good copy kept");
        // a minute is not up yet; 60 s after the failure the secret feed is asked again, alone
        clock.advance(30.0);
        let before = web.calls();
        c.read_on(TODAY);
        assert_eq!(web.calls(), before, "backed off: no request");
        clock.advance(31.0);
        web.queue(Ok(ICS.as_bytes().to_vec()));
        c.read_on(TODAY);
        assert_eq!(web.urls().last().map(String::as_str), Some(secret));
        assert_eq!(web.calls(), before + 1, "the good feed is not due");
    }

    /// A calendar that fails is said to fail (which one, not where it is: the address is a
    /// secret), and what the feed had stays.
    #[test]
    fn a_failing_calendar_is_reported_without_its_address() {
        let secret = "https://calendar.example/private-path?key=private-key";
        let (c, web, clock) = source(&[secret], vec![]);
        web.queue(Ok(ICS.as_bytes().to_vec()));
        let first = c.read_on(TODAY);
        assert_eq!(c.failing(), None);
        clock.advance(31.0 * 60.0);
        web.queue(Err(WebError::Status(503)));
        assert_eq!(c.read_on(TODAY), first, "the last good copy is kept");
        let why = c.failing().expect("reported");
        assert!(why.contains("HTTP 503"), "{why}");
        assert!(!why.contains("private"), "{why}");
        clock.advance(100.0);
        web.queue(Ok(ICS.as_bytes().to_vec()));
        c.read_on(TODAY);
        assert_eq!(c.failing(), None);
    }

    #[test]
    fn a_page_that_is_no_calendar_is_a_failure_and_the_events_stay() {
        let (c, web, clock) = source(&["https://x/cal.ics"], vec![]);
        web.queue(Ok(format!("\u{feff}{ICS}").into_bytes()));
        let first = c.read_on(TODAY);
        assert!(!titles(&first).is_empty());
        clock.advance(31.0 * 60.0);
        web.queue(Ok(b"<!doctype html><title>Sign in</title>".to_vec()));
        assert_eq!(c.read_on(TODAY), first);
        let why = c.failing().expect("reported");
        assert!(why.contains("not a calendar"), "{why}");
        // A calendar with nothing in it is one.
        clock.advance(100.0);
        web.queue(Ok(b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n".to_vec()));
        assert_eq!(titles(&c.read_on(TODAY)), Vec::<String>::new());
        assert_eq!(c.failing(), None);
    }

    #[test]
    fn webcal_is_https_and_nothing_of_ours_is_sent() {
        let (c, web, _) = source(
            &["WebCal://calendar.example/private-path?key=private-key"],
            vec![],
        );
        web.always(Err(WebError::Failed("calendar.example timed out".into())));
        assert_eq!(c.read_on(TODAY)["events"], json!([]));
        assert_eq!(
            web.urls(),
            ["https://calendar.example/private-path?key=private-key"]
        );
        assert!(
            web.seen.lock().unwrap()[0].headers.is_empty(),
            "no credential of ours is sent"
        );
        assert_eq!(web.seen.lock().unwrap()[0].max_bytes, 10 * 1024 * 1024);
    }

    #[derive(Clone, Default)]
    struct Logged(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Logged {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// What `read_on` logs for a feed at `url` that fails with `failure`.
    fn log_of(url: &str, failure: WebError) -> String {
        let (c, web, _) = source(&[url], vec![]);
        web.always(Err(failure));
        // With one subscriber alive, tracing lets the first thread to reach a log line decide for the
        // whole process whether anyone listens: another test, without a subscriber, would silence it
        // here. With two it asks them all.
        let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
        let logged = Logged::default();
        let sink = logged.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || sink.clone())
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(c.read_on(TODAY)["events"], json!([]));
        });
        let bytes = logged.0.lock().unwrap().clone();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[test]
    fn a_failed_feed_is_logged_by_its_host_alone() {
        let secret = "https://user:pw@calendar.example:8443/ical/private-path/basic.ics?key=private-key#frag";
        // each way a feed can fail that names the host in its error text
        for failure in [
            WebError::Failed("calendar.example timed out".into()),
            WebError::Failed("couldn't reach calendar.example".into()),
            WebError::Failed(
                "calendar.example redirected to somewhere that is not allowed, or too many times"
                    .into(),
            ),
            WebError::Status(404),
            WebError::Status(500),
            WebError::Status(302),
        ] {
            for url in [secret, &secret.replace("https://", "webcal://")] {
                let log = log_of(url, failure.clone());
                assert!(
                    log.contains("calendar feed 1 (") && log.contains("calendar.example:8443/…"),
                    "the host is logged: {log}"
                );
                for hidden in [
                    "private-path",
                    "private-key",
                    "basic.ics",
                    "user",
                    "pw@",
                    "frag",
                ] {
                    assert!(!log.contains(hidden), "{hidden:?} in the log: {log}");
                }
            }
        }
    }

    #[test]
    fn titles_are_printable_text() {
        let events = vec![
            ("Stand\u{1b}[31mup\u{202e}\u{200b} now".to_string(), TODAY),
            ("tab\tand\u{7}bell".to_string(), TODAY),
        ];
        let rows = upcoming(&events, TODAY, 1);
        let titles: Vec<_> = rows.iter().map(|r| r["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["Stand[31mup now", "tabandbell"]);
    }

    #[test]
    fn lone_carriage_returns_end_lines_and_newlines_cost_nothing() {
        let cr = "BEGIN:VEVENT\rSUMMARY:Lone\rDTSTART;VALUE=DATE:20261224\rEND:VEVENT\r";
        assert_eq!(parse(cr, TODAY), [("Lone".to_string(), d(2026, 12, 24))]);
        // 1 MB of newlines (and of CRLFs): read once, a line at a time (linear, not quadratic)
        let started = std::time::Instant::now();
        assert!(parse(&"\n".repeat(1024 * 1024), TODAY).is_empty());
        assert!(parse(&"\r\n".repeat(512 * 1024), TODAY).is_empty());
        assert!(started.elapsed() < Duration::from_secs(5));
        // a continuation after a blank line unfolds onto it, as in the text-wide unfolding
        let gap = "BEGIN:VEVENT\n\nSUMMARY:Gap\n\n DTSTART;VALUE=DATE:20261224\nEND:VEVENT\n";
        assert_eq!(parse(gap, TODAY), [("Gap".to_string(), d(2026, 12, 24))]);
    }

    #[test]
    fn today_comes_from_the_clock_in_its_zone() {
        // 2026-11-24 03:00 UTC is still the 23rd in Toronto
        let ts = TimeZone::UTC
            .to_timestamp(jiff::civil::date(2026, 11, 24).at(3, 0, 0, 0))
            .unwrap();
        let (c, _, clock) = source(
            &[],
            vec![
                ("Today".into(), d(2026, 11, 23)),
                ("Tomorrow".into(), d(2026, 11, 24)),
            ],
        );
        clock.set(ts.as_second() as f64);
        assert_eq!(c.read()["events"][0]["days"], json!(0));
        assert_eq!(c.read()["events"][0]["title"], json!("Tomorrow"));
        clock.in_zone(TimeZone::get("America/Toronto").unwrap());
        assert_eq!(c.read()["events"][0]["title"], json!("Today"));
        let p = CountdownsFeed::new(Arc::new(c)).policy();
        assert_eq!(p.period, Duration::from_secs(600));
        assert!(p.always && !p.steady);
    }

    fn config(text: &str) -> (CountdownConfig, Vec<String>) {
        let mut notes = Vec::new();
        let c = bureau_core::config::parse(text)
            .unwrap()
            .countdowns(&mut notes);
        (c, notes)
    }

    #[test]
    fn the_config_reads_urls_days_and_dates_as_python_does() {
        let (c, notes) = config(
            "[countdowns]\nurls = [\"https://x/a.ics\"]\ndays = 30\n\
             [[countdowns.events]]\ntitle = \"Launch\"\ndate = 2026-12-15\n\
             [[countdowns.events]]\ntitle = \"Text date\"\ndate = \"2026-12-20\"\n\
             [[countdowns.events]]\ntitle = \"Stamped\"\ndate = 2026-12-21T10:00:00Z\n\
             [[countdowns.events]]\ntitle = \"No date\"\n\
             [[countdowns.events]]\ntitle = \"Bad date\"\ndate = \"soon\"\n\
             [[countdowns.events]]\ndate = 2026-12-22\n",
        );
        assert_eq!(c.urls, ["https://x/a.ics"]);
        assert_eq!(c.days, 30);
        assert_eq!(
            c.events,
            [
                ("Launch".to_string(), d(2026, 12, 15)),
                ("Text date".to_string(), d(2026, 12, 20)),
                ("Stamped".to_string(), d(2026, 12, 21)),
                ("?".to_string(), d(2026, 12, 22)),
            ]
        );
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("\"No date\"") && notes[0].contains("2026-12-15"));
        // nothing configured: nothing, and 90 days
        assert_eq!(config("").0, CountdownConfig::default());
        assert_eq!(CountdownConfig::default().days, 90);
        assert_eq!(config("[countdowns]\ndays = \"45\"").0.days, 45);
        assert_eq!(config("[countdowns]\ndays = 7.9").0.days, 7);
        let (c, notes) = config("[countdowns]\ndays = \"many\"\nurls = \"https://x\"");
        assert_eq!((c.days, c.urls.len(), notes.len()), (90, 0, 2));
    }
}
