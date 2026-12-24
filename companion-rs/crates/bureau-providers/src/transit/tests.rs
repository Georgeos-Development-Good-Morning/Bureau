//! Transit app source: hours, the call budget, parsing and countdown, with no network (a fake
//! web and a clock the test moves).

use super::*;
use crate::localtime::days_from_civil;
use crate::web::WebError;
use crate::web::fakes::{FakeClock, FakeWeb};

// The tests write the API's replies as JSON values; these read them the way the code reads a body.

fn parse_departures(data: &Value, stops: &[AppStop], now: f64) -> Vec<Row> {
    super::parse_departures(&crate::lenient::from_value(data), stops, now)
}

fn parse_lines(data: &Value, now: f64) -> Vec<Line> {
    super::parse_lines(&crate::lenient::from_value(data), now)
}

fn ts(y: i64, mo: u32, d: u32, h: u32, mi: u32) -> f64 {
    (days_from_civil(y, mo, d) * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60) as f64
}

fn wall(y: i64, mo: u32, d: u32, h: u32, mi: u32) -> Wall {
    Wall::from_secs(ts(y, mo, d, h, mi))
}

fn commute() -> Vec<Window> {
    vec![
        parse_window("mon-fri 06:30-09:30").unwrap(),
        parse_window("mon-fri 15:30-18:30").unwrap(),
    ]
}

// ---- hours -------------------------------------------------------------------------------------

#[test]
fn in_window_follows_the_week_and_the_day() {
    let c = commute();
    assert!(in_window(&c, &wall(2026, 11, 30, 7, 0))); // a Monday
    assert!(!in_window(&c, &wall(2026, 11, 30, 12, 0)));
    assert!(!in_window(&c, &wall(2026, 11, 28, 7, 0))); // Saturday
    assert!(
        !in_window(&c, &wall(2026, 11, 30, 9, 30)),
        "the end is not inside"
    );
    assert!(
        in_window(&[], &wall(2026, 11, 28, 3, 0)),
        "no hours = always"
    );
}

#[test]
fn seconds_left_to_the_end_of_the_month() {
    let c = commute();
    // From Monday 2026-11-30 00:00: one weekday left in November, two 3 h windows.
    assert_eq!(
        window_seconds_left(&c, &wall(2026, 11, 30, 0, 0)),
        6.0 * 3600.0
    );
    // Halfway through the morning window: 1.5 h + 3 h.
    assert_eq!(
        window_seconds_left(&c, &wall(2026, 11, 30, 8, 0)),
        4.5 * 3600.0
    );
    // All day: the seconds to midnight of the 1st.
    assert_eq!(window_seconds_left(&[], &wall(2026, 11, 30, 23, 0)), 3600.0);
    // After the last window of the last weekday: nothing.
    assert_eq!(window_seconds_left(&c, &wall(2026, 11, 30, 19, 0)), 0.0);
}

#[test]
fn the_interval_spreads_the_budget_and_has_a_floor() {
    let cfg = TransitAppConfig {
        windows: commute(),
        ..TransitAppConfig::default()
    };
    // December: 23 weekdays, 6 h each.
    let every = interval(&cfg, 0, &wall(2026, 12, 1, 0, 0)).unwrap();
    assert!(
        (every - 23.0 * 6.0 * 3600.0 / 1450.0).abs() < 1e-9,
        "{every}"
    );
    assert!(every > 180.0, "about 5.7 minutes with this budget");
    // Late in the month with calls to spare: the floor holds.
    assert_eq!(interval(&cfg, 0, &wall(2026, 12, 31, 18, 0)), Some(180.0));
    // Budget spent (the reserve is kept): no more calls.
    assert_eq!(interval(&cfg, 1450, &wall(2026, 12, 1, 0, 0)), None);
    assert_eq!(interval(&cfg, 9999, &wall(2026, 12, 1, 0, 0)), None);
}

// ---- parsing -----------------------------------------------------------------------------------

const NOW: f64 = 1_800_000_000.0;

fn route(
    stop: &str,
    name: &str,
    minutes: &[i64],
    route_type: i64,
    alerts: Value,
    cancelled: &[i64],
) -> Value {
    let items: Vec<Value> = minutes
        .iter()
        .map(|m| {
            json!({"departure_time": NOW + (*m as f64) * 60.0, "is_real_time": true,
                   "is_cancelled": cancelled.contains(m)})
        })
        .collect();
    json!({"global_stop_id": stop, "route_short_name": name, "route_type": route_type,
           "alerts": alerts,
           "merged_itineraries": [{"closest_stop": {"stop_name": "Sherbrooke / Saint-Denis"},
                                   "schedule_items": items}]})
}

fn bus(stop: &str, name: &str, minutes: &[i64]) -> Value {
    route(stop, name, minutes, 3, json!([]), &[])
}

#[test]
fn departures_make_a_row_per_stop_and_route() {
    let data = json!({"route_departures": [
        route("STM:1", "24", &[12, 3, 25, 40], 3, json!([]), &[25]),
        bus("STM:1", "30", &[7]),
        bus("STM:2", "55", &[1]),
        bus("STM:9", "99", &[1]), // not asked for
    ]});
    let stops = [
        AppStop::new("STM:1", "24", "Sherbrooke O"),
        AppStop::new("STM:2", "", ""),
    ];
    let rows = parse_departures(&data, &stops, NOW);
    let names: Vec<(&str, &str)> = rows
        .iter()
        .map(|r| (r.route.as_str(), r.label.as_str()))
        .collect();
    assert_eq!(
        names,
        [("24", "Sherbrooke O"), ("55", "Sherbrooke / Saint-Denis")]
    );
    assert_eq!(
        rows[0].times,
        [NOW + 180.0, NOW + 720.0, NOW + 2400.0],
        "sorted, the cancelled one gone"
    );
    // A stop without a route lists every route there, in the order the reply has them.
    let every = parse_departures(&data, &[AppStop::new("STM:1", "", "")], NOW);
    assert_eq!(
        every.iter().map(|r| r.route.as_str()).collect::<Vec<_>>(),
        ["24", "30"]
    );
}

#[test]
fn departures_survive_junk() {
    let stop = [AppStop::new("STM:1", "", "")];
    assert_eq!(parse_departures(&Value::Null, &stop, NOW), []);
    assert_eq!(parse_departures(&json!([1, 2]), &stop, NOW), []);
    let junk = json!({"route_departures": [null, {"global_stop_id": "STM:1"}, "x"]});
    assert_eq!(
        parse_departures(&junk, &[AppStop::new("STM:1", "24", "")], NOW),
        [Row {
            route: "24".into(),
            label: "STM:1".into(),
            times: vec![]
        }]
    );
}

#[test]
fn rows_are_capped_at_six() {
    let routes: Vec<Value> = (0..10)
        .map(|n| bus("STM:1", &n.to_string(), &[5]))
        .collect();
    let rows = parse_departures(
        &json!({"route_departures": routes}),
        &[AppStop::new("STM:1", "", "")],
        NOW,
    );
    assert_eq!(rows.len(), 6);
}

#[test]
fn times_that_are_not_times_are_dropped() {
    let times = json!([
        NOW + 120.0,
        true,
        "soon",
        null,
        -5,
        1e30,
        NOW + 1e8,
        NOW + 120.0
    ]);
    let items: Vec<Value> = times
        .as_array()
        .unwrap()
        .iter()
        .map(|t| json!({"departure_time": t}))
        .collect();
    let data = json!({"route_departures": [{"global_stop_id": "somewhere", "route_short_name": "1",
        "merged_itineraries": [{"schedule_items": items}]}]});
    let rows = parse_departures(&data, &[AppStop::new("somewhere", "1", "")], NOW);
    assert_eq!(rows[0].times, [NOW + 120.0], "only the plausible one, once");
    // a minute ago still counts, two do not
    let old = json!({"route_departures": [{"global_stop_id": "s", "route_short_name": "1",
        "merged_itineraries": [{"schedule_items": [{"departure_time": NOW - 59.0}, {"departure_time": NOW - 61.0}]}]}]});
    assert_eq!(
        parse_departures(&old, &[AppStop::new("s", "1", "")], NOW)[0].times,
        [NOW - 59.0]
    );
}

#[test]
fn a_bloated_reply_does_not_fill_the_state_file() {
    let items: Vec<Value> = (0..500)
        .map(|n| json!({"departure_time": NOW + 20.0 * f64::from(n)}))
        .collect();
    let data = json!({"route_departures": [{"global_stop_id": "s", "route_short_name": "1",
        "merged_itineraries": [{"schedule_items": items}]}]});
    let rows = parse_departures(&data, &[AppStop::new("s", "1", "")], NOW);
    assert_eq!(rows[0].times.len(), 64);
    assert_eq!(rows[0].times[0], NOW, "the soonest ones are the ones kept");
}

#[test]
fn metro_lines_come_from_metro_routes_with_active_alerts() {
    let alert = json!({"title": "<b>Service disruption</b> between Berri-UQAM and Lionel-Groulx",
                       "active_periods": [{"start": NOW - 60.0, "end": null}]});
    let old = json!({"title": "Was a problem", "active_periods": [{"start": NOW - 7200.0, "end": NOW - 3600.0}]});
    let data = json!({"route_departures": [
        route("STM:M1", "1", &[2], 1, json!([old]), &[]),
        route("STM:M2", "2", &[2], 1, json!([alert]), &[]),
        route("STM:M2", "2", &[5], 1, json!([]), &[]), // the other direction, no alert
        route("STM:B", "24", &[2], 3, json!([alert]), &[]), // a bus, not a line
    ]});
    assert_eq!(
        parse_lines(&data, NOW),
        [
            Line {
                id: "1".into(),
                text: None
            },
            Line {
                id: "2".into(),
                text: Some("Service disruption between Berri-UQAM and Lionel-Groulx".into())
            },
        ]
    );
}

#[test]
fn a_description_stands_in_for_a_missing_title() {
    let alert = json!({"title": "  ", "description": "Elevator <i>out</i>"});
    let data = json!({"route_departures": [route("STM:M4", "4", &[1], 1, json!([alert]), &[])]});
    assert_eq!(
        parse_lines(&data, NOW)[0].text.as_deref(),
        Some("Elevator out")
    );
}

#[test]
fn countdown_and_running_out() {
    let rows = [
        Row {
            route: "24".into(),
            label: "A".into(),
            times: vec![NOW + 30.0, NOW + 600.0, NOW + 1200.0, NOW + 1800.0],
        },
        Row {
            route: "55".into(),
            label: "B".into(),
            times: vec![NOW - 60.0],
        },
    ];
    let fresh = countdown(&rows, NOW, 60.0);
    assert_eq!(fresh.len(), 2);
    assert_eq!(fresh[0].minutes, [0, 10, 20]);
    assert_eq!(
        fresh[1].minutes,
        Vec::<i64>::new(),
        "fresh: truly nothing coming"
    );
    let later = countdown(&rows, NOW + 900.0, 900.0);
    assert_eq!(later.len(), 1, "old: the empty row is unknown");
    assert_eq!(later[0].minutes, [5, 15]);
    // more than 99 minutes away is not shown
    let far = [Row {
        route: "1".into(),
        label: "x".into(),
        times: vec![NOW + 100.0 * 60.0],
    }];
    assert_eq!(countdown(&far, NOW, 0.0)[0].minutes, Vec::<i64>::new());
}

#[test]
fn quote_plus_matches_python() {
    assert_eq!(urlencode("STM:1,STM:2"), "STM%3A1%2CSTM%3A2");
    assert_eq!(urlencode("a b~c_d.e-f"), "a+b~c_d.e-f");
    assert_eq!(urlencode("é"), "%C3%A9");
}

// ---- the source: budget, hours and the saved state -------------------------------------------

fn reply(clock_ts: f64) -> Vec<u8> {
    json!({"route_departures": [{"global_stop_id": "STM:1", "route_short_name": "24", "merged_itineraries": [
        {"schedule_items": [{"departure_time": clock_ts + 240.0}, {"departure_time": clock_ts + 540.0}]}]}]})
    .to_string()
    .into_bytes()
}

struct Rig {
    app: TransitApp,
    web: Arc<FakeWeb>,
    clock: Arc<FakeClock>,
    dir: tempfile::TempDir,
}

fn config(dir: &Path) -> TransitAppConfig {
    TransitAppConfig {
        api_key: Token::new("k-SECRET-9"),
        stops: vec![AppStop::new("STM:1", "24", "A")],
        windows: commute(),
        state: Some(dir.join("state.json")),
        ..TransitAppConfig::default()
    }
}

fn rig(start: f64) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let (web, clock) = (FakeWeb::new(), FakeClock::at(start));
    let app = TransitApp::new(config(dir.path()), web.clone(), clock.clone());
    Rig {
        app,
        web,
        clock,
        dir,
    }
}

fn again(r: &Rig) -> TransitApp {
    TransitApp::new(config(r.dir.path()), r.web.clone(), r.clock.clone())
}

fn minutes(p: &Payload) -> Vec<i64> {
    p["departures"][0]["minutes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_i64().unwrap())
        .collect()
}

#[test]
fn it_calls_only_in_hours_and_counts_down_between() {
    let r = rig(ts(2026, 11, 30, 12, 0)); // Monday noon: outside the hours
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 0))));
    assert!(r.app.read().is_empty());
    assert_eq!(r.web.calls(), 0);

    r.clock.set(ts(2026, 11, 30, 7, 0)); // inside: the first call
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 0))));
    let first = r.app.read();
    assert_eq!(
        first["departures"],
        json!([{"route": "24", "label": "A", "minutes": [4, 9]}])
    );
    assert_eq!(r.web.calls(), 1);
    let seen = r.web.seen.lock().unwrap()[0].clone();
    assert!(seen.url.starts_with(API), "{}", seen.url);
    assert!(seen.url.contains("stop_departures") && seen.url.contains("global_stop_ids=STM%3A1"));
    assert!(
        !seen.url.contains("SECRET"),
        "the key is never in the address: {}",
        seen.url
    );
    assert!(
        seen.headers
            .contains(&("apiKey".into(), "k-SECRET-9".into()))
    );
    assert_eq!(seen.max_bytes, MAX_REPLY);

    r.clock.advance(120.0); // two minutes on: no call, counted down
    assert_eq!(minutes(&r.app.read()), [2, 7]);
    assert_eq!(r.web.calls(), 1);
}

/// The hours are the local ones, daylight saving included: "mon-fri 06:30-09:30" in Toronto is
/// 11:30-14:30 UTC in winter and 10:30-13:30 UTC in summer. An explicit zone, not the machine's.
#[test]
fn the_hours_follow_the_zone_across_the_clock_changes() {
    let toronto = jiff::tz::TimeZone::get("America/Toronto").unwrap();
    // (UTC reading, whether the commute hours are on)
    for (when, on, why) in [
        // Spring forward: Sunday 2026-03-08 02:00 EST -> 03:00 EDT.
        (ts(2026, 3, 6, 11, 0), false, "Fri 06:00 EST"),
        (ts(2026, 3, 6, 12, 0), true, "Fri 07:00 EST"),
        (ts(2026, 3, 9, 10, 0), false, "Mon 06:00 EDT"),
        (
            ts(2026, 3, 9, 11, 0),
            true,
            "Mon 07:00 EDT (an hour earlier in UTC than the Friday)",
        ),
        (ts(2026, 3, 9, 13, 29), true, "Mon 09:29 EDT"),
        (
            ts(2026, 3, 9, 13, 30),
            false,
            "Mon 09:30 EDT: the end is not inside",
        ),
        // Fall back: Sunday 2026-11-01 02:00 EDT -> 01:00 EST.
        (ts(2026, 10, 30, 10, 0), false, "Fri 06:00 EDT"),
        (ts(2026, 10, 30, 11, 0), true, "Fri 07:00 EDT"),
        (ts(2026, 11, 2, 11, 0), false, "Mon 06:00 EST"),
        (
            ts(2026, 11, 2, 12, 0),
            true,
            "Mon 07:00 EST (an hour later in UTC than the Friday)",
        ),
        // The weekend either side of the change is off whatever the hour.
        (ts(2026, 3, 8, 12, 0), false, "Sun"),
        (ts(2026, 11, 1, 12, 0), false, "Sun"),
    ] {
        let r = rig(when);
        r.clock.in_zone(toronto.clone());
        let wall = r.app.wall(when);
        assert_eq!(in_window(&commute(), &wall), on, "{why}");
        r.web.always(Ok(reply(when)));
        let got = r.app.read();
        assert_eq!(r.web.calls(), usize::from(on), "{why}");
        assert_eq!(!got.is_empty(), on, "{why}");
    }
}

/// The month of the budget is the local month: the first evening of December in Toronto is
/// still November's budget.
#[test]
fn the_month_of_the_budget_is_the_local_month() {
    let r = rig(ts(2026, 11, 30, 12, 0));
    r.clock
        .in_zone(jiff::tz::TimeZone::get("America/Toronto").unwrap());
    r.web.always(Ok(reply(ts(2026, 11, 30, 12, 0))));
    r.app.read(); // Monday 07:00 EST
    assert_eq!(r.app.calls_this_month(), 1);
    // 03:00 UTC on 1 December is 22:00 on 30 November in Toronto: the same month.
    r.clock.set(ts(2026, 12, 1, 3, 0));
    assert_eq!(r.app.calls_this_month(), 1);
    // 05:00 UTC is midnight: December, a new count.
    r.clock.set(ts(2026, 12, 1, 5, 0));
    assert_eq!(r.app.calls_this_month(), 0);
}

#[test]
fn the_budget_survives_a_restart() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 0))));
    r.app.read();
    assert_eq!(r.web.calls(), 1);
    let restarted = again(&r); // a minute later
    r.clock.advance(60.0);
    let p = restarted.read();
    assert_eq!(r.web.calls(), 1, "the last call is remembered");
    assert_eq!(restarted.calls_this_month(), 1);
    assert_eq!(minutes(&p), [3, 8], "and so is the reading, counted down");
    // a new month starts the count again
    r.clock.set(ts(2026, 12, 1, 7, 0));
    assert_eq!(restarted.calls_this_month(), 0);
    restarted.read();
    assert_eq!(restarted.calls_this_month(), 1);
}

#[test]
fn a_spent_budget_stops_calling() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    std::fs::write(
        r.dir.path().join("state.json"),
        r#"{"month": "2026-11", "calls": 1450}"#,
    )
    .unwrap();
    let app = again(&r);
    assert!(app.read().is_empty());
    assert_eq!(r.web.calls(), 0);
    // the monthly figure is the ceiling: with 1,500 used nothing more, whatever the reserve
    let cfg = TransitAppConfig {
        reserve: 0,
        monthly_calls: 3,
        ..config(r.dir.path())
    };
    std::fs::write(
        r.dir.path().join("state.json"),
        r#"{"month": "2026-11", "calls": 3}"#,
    )
    .unwrap();
    assert!(
        TransitApp::new(cfg, r.web.clone(), r.clock.clone())
            .read()
            .is_empty()
    );
    assert_eq!(r.web.calls(), 0);
}

#[test]
fn a_failure_counts_a_call_and_backs_off() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    r.web.always(Err(WebError::Status(429)));
    assert!(r.app.read().is_empty());
    assert_eq!(r.web.calls(), 1);
    assert_eq!(
        r.app.calls_this_month(),
        1,
        "counted whether it worked or not"
    );
    // The interval has passed, but the backoff (60 s of real waiting) has not.
    r.clock.advance_wall(200.0);
    r.app.read();
    assert_eq!(r.web.calls(), 1, "backing off");
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 3))));
    r.clock.advance(61.0);
    r.app.read();
    assert_eq!(r.web.calls(), 2, "tried again after the wait");
    assert_eq!(r.app.calls_this_month(), 2);
}

#[test]
fn it_keeps_nothing_it_cannot_count_down_through_a_failed_call() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 0))));
    r.app.read();
    r.clock.advance(1800.0); // 07:30, due again
    r.web
        .always(Err(WebError::Failed("couldn't reach it".into())));
    let p = r.app.read();
    assert_eq!(r.web.calls(), 2);
    assert!(
        p.get("departures").is_none(),
        "the old times have passed: the row is left out, not shown as empty"
    );
}

#[test]
fn a_refused_key_ends_the_calls_with_one_line() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    r.web.always(Err(WebError::Status(401)));
    assert!(r.app.read().is_empty());
    assert_eq!(r.web.calls(), 1);
    for (day, hour) in [(1, 7), (2, 7), (2, 16), (3, 8)] {
        r.clock.set(ts(2026, 12, day, hour, 0));
        r.clock.advance(100_000.0);
        r.app.read();
    }
    assert_eq!(r.web.calls(), 1, "no retry storm after a 401");
}

/// The reading carries its failure: the departures it had stay (counted down, with their age),
/// and what went wrong is said without the key.
#[test]
fn a_failing_service_is_reported_beside_the_reading_it_keeps() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    assert_eq!(r.app.trouble(), None, "nothing tried yet");
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 0))));
    let fresh = r.app.read();
    assert!(fresh.get("departures").is_some());
    assert_eq!(r.app.trouble(), None);
    assert!(
        fresh.get("age_s").is_none(),
        "a reading just taken has no age"
    );
    r.clock.advance_wall(130.0);
    let counted = r.app.read();
    assert!(
        counted.get("age_s").is_none(),
        "the next call is not due yet"
    );
    r.clock.advance_wall(170.0);
    r.web.always(Err(WebError::Status(500)));
    let kept = r.app.read();
    assert_eq!(kept["age_s"], 300, "its call failed: old, and how old");
    let why = r.app.trouble().expect("the failure is reported");
    assert!(why.starts_with("failing: HTTP 500"), "{why}");
    assert!(!why.contains("test-key"), "never the key: {why}");
    r.clock.advance(300.0);
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 35))));
    r.clock.advance_wall(10.0);
    r.app.read();
    assert_eq!(r.app.trouble(), None, "working again");
}

/// The board greys departures from 150 s, and two calls are at least 180 s apart: read every
/// minute through a whole commute, a working service never looks old.
#[test]
fn a_working_service_never_looks_old_between_its_calls() {
    let start = ts(2026, 12, 1, 7, 0); // Tuesday, a whole month's budget ahead
    let r = rig(start);
    for minute in 0..120 {
        let now = start + f64::from(minute) * 60.0;
        r.web.always(Ok(reply(now)));
        let p = r.app.read();
        assert!(p.get("departures").is_some(), "minute {minute}");
        assert_eq!(p.get("age_s"), None, "minute {minute}");
        r.clock.advance(60.0);
    }
    assert!(r.web.calls() < 60, "{} calls: far apart", r.web.calls());
}

/// Calls spread over whole days are up to half an hour apart: "Live" stops at ten minutes.
#[test]
fn a_reading_past_ten_minutes_is_old_even_before_the_next_call() {
    let r = rig(ts(2026, 12, 1, 7, 0));
    let app = TransitApp::new(
        TransitAppConfig {
            windows: Vec::new(),
            ..config(r.dir.path())
        },
        r.web.clone(),
        r.clock.clone(),
    );
    r.web.always(Ok(reply(ts(2026, 12, 1, 7, 10))));
    app.read();
    r.clock.advance(600.0);
    assert_eq!(app.read().get("age_s"), None);
    r.clock.advance(60.0);
    assert_eq!(app.read()["age_s"], 660);
    assert_eq!(r.web.calls(), 1, "no call was due");
}

#[test]
fn a_reading_is_old_soon_after_the_budget_is_spent() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    let app = TransitApp::new(
        TransitAppConfig {
            reserve: 0,
            monthly_calls: 1,
            ..config(r.dir.path())
        },
        r.web.clone(),
        r.clock.clone(),
    );
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 0))));
    app.read();
    r.clock.advance(120.0);
    assert_eq!(app.read()["age_s"], 120, "nothing will replace it");
}

#[test]
fn a_refused_key_is_reported_until_the_companion_restarts() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    r.web.always(Err(WebError::Status(401)));
    r.app.read();
    let why = r.app.trouble().expect("refused");
    assert!(why.contains("refused"), "{why}");
    r.clock.advance(100_000.0);
    r.app.read();
    assert!(r.app.trouble().is_some_and(|t| t.contains("refused")));
}

#[test]
fn a_403_is_a_refusal_too_and_a_500_is_not() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    r.web.always(Err(WebError::Status(403)));
    r.app.read();
    r.clock.set(ts(2026, 11, 30, 9, 0));
    r.clock.advance(1_000_000.0);
    r.app.read();
    assert_eq!(r.web.calls(), 1);

    let r = rig(ts(2026, 11, 30, 7, 0));
    r.web.always(Err(WebError::Status(500)));
    r.app.read();
    r.clock.set(ts(2026, 11, 30, 8, 0));
    r.clock.advance(2000.0);
    r.app.read();
    assert_eq!(r.web.calls(), 2, "a server error is retried later");
}

#[test]
fn capabilities_need_a_key_and_stops() {
    let make = |cfg: TransitAppConfig| TransitApp::new(cfg, FakeWeb::new(), FakeClock::at(0.0));
    let key = || Token::new("k");
    let stops = || vec![AppStop::new("STM:1", "", "")];
    assert!(
        !make(TransitAppConfig {
            api_key: key(),
            ..Default::default()
        })
        .available()
    );
    assert!(
        !make(TransitAppConfig {
            stops: stops(),
            ..Default::default()
        })
        .available()
    );
    assert!(
        make(TransitAppConfig {
            api_key: key(),
            stops: stops(),
            ..Default::default()
        })
        .available()
    );
}

#[test]
fn without_a_key_nothing_is_asked() {
    let dir = tempfile::tempdir().unwrap();
    let (web, clock) = (FakeWeb::new(), FakeClock::at(ts(2026, 11, 30, 7, 0)));
    let cfg = TransitAppConfig {
        api_key: Token::new(""),
        ..config(dir.path())
    };
    let app = TransitApp::new(cfg, web.clone(), clock);
    assert!(app.read().is_empty());
    assert_eq!(web.calls(), 0);
    let feed = TransitFeed::new(Arc::new(app));
    assert!(
        feed.capabilities().is_empty(),
        "no key: the capability is absent"
    );
}

#[test]
fn the_feed_sends_every_reading_every_minute_with_a_long_timeout() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    let feed = TransitFeed::new(Arc::new(r.app));
    let p = feed.policy();
    assert_eq!(p.period, Duration::from_secs(60));
    assert!(p.always && p.timeout >= Duration::from_secs(60));
    assert_eq!(feed.name(), "transit");
    assert_eq!(feed.capabilities(), ["transit"]);
}

// ---- the saved state -------------------------------------------------------------------------

#[test]
fn state_with_impossible_numbers_is_cleaned() {
    let r = rig(1000.0);
    // (Python's file could hold NaN and Infinity; those are not JSON here and drop the file.)
    let state = r#"{"month": "2026-12", "calls": 3, "last_call": false, "fetched_at": 1000,
        "rows": [{"route": "1", "label": "Station", "times": [1120, true, -1, 1e30, 99999999, "x"]}, {"route": 5}],
        "lines": [{"id": "9", "status": "normal"}, {"id": "2", "status": "alert", "text": "Slow"},
                  {"id": "1", "status": "odd"}, {"id": "4", "status": "normal"}]}"#;
    std::fs::write(r.dir.path().join("state.json"), state).unwrap();
    let app = again(&r);
    let inner = app.inner();
    assert_eq!(
        (inner.month.as_str(), inner.calls, inner.last_call),
        ("2026-12", 3, 0.0)
    );
    assert_eq!(
        inner.rows,
        [Row {
            route: "1".into(),
            label: "Station".into(),
            times: vec![1120.0]
        }]
    );
    assert_eq!(
        inner.lines,
        [
            Line {
                id: "2".into(),
                text: Some("Slow".into())
            },
            Line {
                id: "4".into(),
                text: None
            },
        ]
    );
}

#[test]
fn state_that_is_not_ours_never_crashes_and_costs_the_month() {
    // A file that is there but has no readable budget is not a fresh start: that would let a
    // damaged or planted file reset the count. The month is counted as spent.
    let bad = [
        "",
        "[1]",
        "not json",
        "{\"calls\": \"many\"}",
        "{\"month\": \"2026-11\"}",
        "{\"month\": 5, \"calls\": 1}",
        "{\"month\": \"2026-11\", \"calls\": -1}",
        "\u{0}\u{0}",
    ];
    for text in bad {
        let r = rig(ts(2026, 11, 30, 7, 0));
        r.web.always(Ok(reply(ts(2026, 11, 30, 7, 0))));
        let path = r.dir.path().join("state.json");
        std::fs::write(&path, text).unwrap();
        let app = again(&r);
        assert_eq!(app.calls_this_month(), 1500, "{text:?}");
        assert!(app.read().is_empty(), "{text:?}");
        assert_eq!(r.web.calls(), 0, "{text:?}: nothing is spent");
        // The file was rewritten that way, so the next month starts the count again.
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["month"], "2026-11", "{text:?}");
        assert_eq!(saved["calls"], 1500, "{text:?}");
        r.clock.set(ts(2026, 12, 1, 7, 0));
        r.web.always(Ok(reply(ts(2026, 12, 1, 7, 0))));
        let p = again(&r).read();
        assert_eq!(r.web.calls(), 1, "{text:?}: calls resume in the new month");
        assert_eq!(minutes(&p), [4, 9], "{text:?}");
    }
    // far too big to be ours: never read whole, and the same
    let r = rig(ts(2026, 11, 30, 7, 0));
    std::fs::write(r.dir.path().join("state.json"), vec![b' '; 2 * 1024 * 1024]).unwrap();
    assert_eq!(again(&r).calls_this_month(), 1500);
    // No file at all is a fresh start.
    let r = rig(ts(2026, 11, 30, 7, 0));
    assert_eq!(r.app.calls_this_month(), 0);
}

#[test]
fn a_state_from_the_future_is_clamped_and_never_holds_calls_back() {
    let now = ts(2026, 11, 30, 7, 0);
    let r = rig(now);
    let future = now + 86_400.0 * 30.0;
    let state = format!(
        r#"{{"month": "2026-11", "calls": 2, "last_call": {future}, "fetched_at": {future},
           "rows": [{{"route": "24", "label": "A", "times": [{}]}}], "lines": []}}"#,
        now + 120.0
    );
    std::fs::write(r.dir.path().join("state.json"), state).unwrap();
    let app = again(&r);
    {
        let inner = app.inner();
        assert_eq!((inner.last_call, inner.fetched_at), (now, now));
    }
    // With the clamp a last call "next month" does not hold calls back: one is made once the
    // interval since now has passed.
    r.clock.advance(300.0);
    r.web.always(Ok(reply(r.clock.now())));
    app.read();
    assert_eq!(r.web.calls(), 1);
}

#[test]
fn a_reading_from_before_the_clock_was_set_back_is_stale_not_fresh() {
    let now = ts(2026, 11, 30, 7, 0);
    let r = rig(now);
    r.web.always(Ok(reply(now)));
    assert_eq!(minutes(&r.app.read()), [4, 9]);
    r.clock.advance_wall(-3600.0);
    let p = r.app.read();
    assert!(
        !p.contains_key("departures") && !p.contains_key("lines"),
        "a negative age is of unknown age: {p:?}"
    );
}

#[test]
fn service_names_are_printable_and_fit_the_board() {
    let data = json!({"route_departures": [
        {"global_stop_id": "STM:1", "route_short_name": "2\u{1b}[31m4-LONGROUTE",
         "merged_itineraries": [{"closest_stop": {"stop_name": format!("Sher\u{1b}[2Jbrooke\n{}", "x".repeat(80))},
            "schedule_items": [{"departure_time": NOW + 120.0}]}]}]});
    let rows = parse_departures(&data, &[AppStop::new("STM:1", "", "")], NOW);
    assert_eq!(rows[0].route, "2[31m4-");
    assert!(rows[0].label.len() <= 39 && rows[0].label.starts_with("Sher[2Jbrooke"));
    assert!(!rows[0].label.chars().any(char::is_control));
    // A configured route is matched as written, then shown clipped; a configured label too.
    let data = json!({"route_departures": [bus("STM:1", "12345678901", &[2])]});
    let rows = parse_departures(
        &data,
        &[AppStop::new("STM:1", "12345678901", &"é".repeat(40))],
        NOW,
    );
    assert_eq!(rows[0].route, "1234567");
    assert_eq!(rows[0].times.len(), 1, "the row is found by its full name");
    assert_eq!(rows[0].label, "é".repeat(19));
}

#[test]
fn route_and_label_read_back_from_the_state_file_are_cleaned_too() {
    let r = rig(1000.0);
    let state = format!(
        r#"{{"month": "2026-12", "calls": 3, "last_call": 0, "fetched_at": 1000,
        "rows": [{{"route": "2\u001b4-LONGROUTE", "label": "{}\u0007Station", "times": []}}],
        "lines": [{{"id": "1", "status": "alert", "text": "Slow\u001b[0m down"}}]}}"#,
        "y".repeat(80)
    );
    std::fs::write(r.dir.path().join("state.json"), state).unwrap();
    let app = again(&r);
    let inner = app.inner();
    assert_eq!(inner.rows[0].route, "24-LONG");
    assert_eq!(inner.rows[0].label, "y".repeat(39));
    assert_eq!(inner.lines[0].text.as_deref(), Some("Slow[0m down"));
}

#[test]
fn what_is_saved_is_what_python_wrote() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 0))));
    r.app.read();
    let text = std::fs::read_to_string(r.dir.path().join("state.json")).unwrap();
    let saved: Value = serde_json::from_str(&text).unwrap();
    let keys: Vec<&String> = saved.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["month", "calls", "last_call", "fetched_at", "rows", "lines"]
    );
    assert_eq!(saved["month"], "2026-11");
    assert_eq!(saved["calls"], 1);
    assert_eq!(saved["rows"][0]["route"], "24");
    assert_eq!(saved["rows"][0]["times"].as_array().unwrap().len(), 2);
    assert!(!text.contains("SECRET"), "the key is not in the file");
    assert!(!text.contains("NaN") && !text.contains("Infinity"));
}

#[test]
fn a_state_file_that_python_wrote_is_read() {
    let r = rig(ts(2026, 11, 30, 7, 1));
    let t0 = ts(2026, 11, 30, 7, 0);
    let python = format!(
        r#"{{"month": "2026-11", "calls": 12, "last_call": {t0}, "fetched_at": {t0},
           "rows": [{{"route": "24", "label": "A", "times": [{}, {}]}}], "lines": [{{"id": "1", "status": "normal"}}]}}"#,
        t0 + 240.0,
        t0 + 540.0
    );
    std::fs::write(r.dir.path().join("state.json"), python).unwrap();
    let app = again(&r);
    let p = app.read();
    assert_eq!(
        r.web.calls(),
        0,
        "a minute after the last call: nothing due"
    );
    assert_eq!(minutes(&p), [3, 8]);
    assert_eq!(p["lines"], json!([{"id": "1", "status": "normal"}]));
    assert_eq!(app.calls_this_month(), 12);
}

#[test]
fn a_budget_that_cannot_be_read_just_now_skips_the_round_and_is_left_alone() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 0))));
    let path = r.dir.path().join("state.json");
    // A folder in the file's place can be opened or not, but never read: an I/O error, as a
    // file held by the antivirus or a disk error gives.
    std::fs::create_dir(&path).unwrap();
    let app = again(&r);
    assert_eq!(app.calls_this_month(), 0, "not counted as spent");
    assert!(app.read().is_empty());
    assert!(app.get("nearby_stops", &[]).is_err());
    assert_eq!(r.web.calls(), 0, "no call without knowing the budget");
    assert!(path.is_dir(), "nothing written in its place");
    // Readable again, with the month's count as it was: the calls go on from there.
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, r#"{"month": "2026-11", "calls": 7}"#).unwrap();
    r.clock.advance(RETRY_CAP_S);
    app.read();
    assert_eq!((r.web.calls(), app.calls_this_month()), (1, 8));
}

#[cfg(unix)]
#[test]
fn a_linked_state_file_is_never_followed() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    let elsewhere = r.dir.path().join("elsewhere.json");
    std::fs::write(&elsewhere, r#"{"month": "2026-11", "calls": 1450}"#).unwrap();
    std::os::unix::fs::symlink(&elsewhere, r.dir.path().join("state.json")).unwrap();
    let app = again(&r);
    assert_eq!(app.inner().calls, 0, "not read through the link");
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 0))));
    assert!(app.read().is_empty());
    assert_eq!(
        r.web.calls(),
        0,
        "the budget couldn't be kept, so nothing is spent"
    );
    assert_eq!(
        std::fs::read_to_string(&elsewhere).unwrap(),
        r#"{"month": "2026-11", "calls": 1450}"#,
        "and never written through it"
    );
}

#[test]
fn two_processes_sharing_the_file_make_one_call_between_them() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    let other = again(&r);
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 0))));
    std::thread::scope(|s| {
        s.spawn(|| r.app.read());
        s.spawn(|| other.read());
    });
    assert_eq!(
        r.web.calls(),
        1,
        "the second sees the first's reservation under the lock"
    );
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(r.dir.path().join("state.json")).unwrap())
            .unwrap();
    assert_eq!(saved["calls"], 1);
}

#[test]
fn calls_made_while_a_request_is_on_its_way_are_kept() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    let state = r.dir.path().join("state.json");
    // The reply arrives "later": by then another process has spent two more calls.
    struct Meanwhile(Arc<FakeWeb>, PathBuf);
    impl WebGet for Meanwhile {
        fn get(
            &self,
            u: &str,
            h: &[(&str, &str)],
            m: usize,
            t: Duration,
        ) -> Result<Vec<u8>, WebError> {
            let mut s: Value =
                serde_json::from_str(&std::fs::read_to_string(&self.1).unwrap()).unwrap();
            s["calls"] = (s["calls"].as_u64().unwrap() + 2).into();
            std::fs::write(&self.1, s.to_string()).unwrap();
            self.0.get(u, h, m, t)
        }
    }
    r.web.always(Ok(reply(ts(2026, 11, 30, 7, 0))));
    let app = TransitApp::new(
        config(r.dir.path()),
        Arc::new(Meanwhile(r.web.clone(), state.clone())),
        r.clock.clone(),
    );
    app.read();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(
        saved["calls"], 3,
        "the reservation and the two made meanwhile"
    );
    assert!(
        !saved["rows"].as_array().unwrap().is_empty(),
        "and the reading"
    );
}

#[test]
fn an_error_text_never_carries_the_key() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    r.web.always(Err(WebError::Failed(
        "couldn't talk to it (k-SECRET-9 in a header)".into(),
    )));
    let f = r.app.refresh(r.clock.now()).err().unwrap();
    assert!(!f.text.contains("SECRET"), "{}", f.text);
    assert!(f.text.contains("[redacted]"));
}

#[test]
fn a_reply_that_is_not_json_is_a_failure_not_a_crash() {
    let r = rig(ts(2026, 11, 30, 7, 0));
    r.web.always(Ok(b"<html>captive portal</html>".to_vec()));
    assert!(r.app.read().is_empty());
    assert_eq!(r.web.calls(), 1);
    r.clock.advance(1000.0);
    let f = r.app.refresh(r.clock.now()).err().unwrap();
    assert!(f.text.contains("not JSON") && !f.refused, "{}", f.text);
}

// ---- config ------------------------------------------------------------------------------------

#[test]
fn the_config_is_the_section_with_its_key_and_state_file() {
    let cfg = bureau_core::config::parse(
        "[transit_app]\nhours = [\"mon-fri 06:30-09:30\", \"mon-fri 15:30-18:30\"]\n[[transit_app.stops]]\nstop = \"STM:52552\"\nroute = \"24\"\nlabel = \"Sherbrooke O\"\n",
    )
    .unwrap();
    let section = cfg.transit(&mut Vec::new()).app.unwrap();
    let mut notes = Vec::new();
    let c = TransitAppConfig::from_section(
        section.clone(),
        Path::new("/cfg"),
        Token::new("secret-key"),
        &mut notes,
    );
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(c.windows, commute());
    assert_eq!(c.stops, [AppStop::new("STM:52552", "24", "Sherbrooke O")]);
    assert_eq!(
        c.state,
        Some(Path::new("/cfg").join("transit-app-state.json"))
    );
    assert_eq!(
        (c.monthly_calls, c.reserve, c.min_interval_s, c.metro),
        (1500, 50, 180.0, true)
    );
    assert!(!format!("{c:?}").contains("secret-key"));
    TransitAppConfig::from_section(section, Path::new("."), Token::new(""), &mut notes);
    assert!(notes.len() == 1 && notes[0].contains("no key"), "{notes:?}");
}

// ---- typed reading of odd replies ----------------------------------------------------------------

/// Straight from bytes, as a reply arrives: fields the code doesn't use are skipped whole, and
/// entries or fields of the wrong type are left out without stopping the rest.
#[test]
fn a_reply_with_odd_shapes_and_extra_fields_is_still_read() {
    let body = br#"{"extra": {"deep": [[[1]], {"x": null}]}, "route_departures": [
        7, null, "x",
        {"global_stop_id": "STM:1", "route_short_name": 24, "unknown": [1, 2],
         "merged_itineraries": [
           3,
           {"closest_stop": [1], "schedule_items": [
              {"departure_time": 1800000100}, {"departure_time": "soon"}, 5,
              {"departure_time": 1800000200, "is_cancelled": 1},
              {"departure_time": 1800000300, "is_cancelled": 0}]},
           {"closest_stop": {"stop_name": "Rue X"}, "schedule_items": {"a": 1}}],
         "alerts": "none"}]}"#;
    let reply: StopDepartures = lenient::from_slice(body).unwrap();
    let stops = [AppStop::new("STM:1", "24", "")];
    let rows = super::parse_departures(&reply, &stops, 1_800_000_000.0);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].route, "24", "a number route reads as itself");
    assert_eq!(
        rows[0].label, "Rue X",
        "the stop's own name, when no label is set"
    );
    assert_eq!(
        rows[0].times,
        [1_800_000_100.0, 1_800_000_300.0],
        "the cancelled one, the text and the number alone are left out"
    );
    assert!(super::parse_lines(&reply, 1_800_000_000.0).is_empty());
    // A root that isn't an object is an empty reply; text that isn't JSON is an error.
    let empty: StopDepartures = lenient::from_slice(b"[]").unwrap();
    assert!(
        super::parse_departures(&empty, &stops, 0.0)[0]
            .times
            .is_empty()
    );
    assert!(lenient::from_slice::<StopDepartures>(b"{\"route_departures\": [").is_err());
}

// ---- bureau transit-find ----------------------------------------------------------------------

fn finder(r: &Rig) -> TransitApp {
    // The user's hours don't matter to a lookup; the budget does.
    let cfg = TransitAppConfig {
        windows: Vec::new(),
        ..config(r.dir.path())
    };
    TransitApp::new(cfg, r.web.clone(), r.clock.clone())
}

#[test]
fn find_stops_makes_two_counted_calls_and_lists_the_routes_at_each() {
    let r = rig(NOW);
    r.web.queue(Ok(json!({"stops": [
        {"global_stop_id": "STM:1", "stop_name": "Sherbrooke", "stop_code": "52552", "distance": 80},
        {"global_stop_id": "STM:2", "stop_name": "Berri-UQAM", "distance": 300.9},
        {"stop_name": "no id"}, "junk"]})
    .to_string()
    .into_bytes()));
    r.web.queue(Ok(json!({"route_departures": [
        {"global_stop_id": "STM:1", "route_short_name": "24"},
        {"global_stop_id": "STM:2", "route_short_name": "1"},
        {"global_stop_id": "STM:2", "route_short_name": "2"},
        {"global_stop_id": "STM:2"}]})
    .to_string()
    .into_bytes()));
    let app = finder(&r);
    let found = find_stops(&app, 45.5, -73.5, 400).unwrap();
    assert_eq!(
        found,
        [
            FoundStop {
                id: "STM:1".into(),
                name: "Sherbrooke".into(),
                code: "52552".into(),
                metres: 80,
                routes: vec!["24".into()]
            },
            FoundStop {
                id: "STM:2".into(),
                name: "Berri-UQAM".into(),
                code: String::new(),
                metres: 300,
                routes: vec!["1".into(), "2".into()]
            },
        ]
    );
    assert_eq!(app.calls_this_month(), 2);
    let urls = r.web.urls();
    assert_eq!(urls.len(), 2);
    assert!(
        urls[0].contains("nearby_stops?lat=45.5&lon=-73.5&max_distance=400"),
        "{urls:?}"
    );
    assert!(
        urls[1].contains("stop_departures?global_stop_ids=STM%3A1%2CSTM%3A2&max_num_departures=1"),
        "{urls:?}"
    );
    // The key travels in a header only.
    assert!(urls.iter().all(|u| !u.contains("SECRET")));
    let seen = r.web.seen.lock().unwrap();
    assert!(
        seen[0]
            .headers
            .iter()
            .any(|(n, v)| n == "apiKey" && v == "k-SECRET-9")
    );
    // The budget was written down, so a later run (or the feed) counts them.
    let state = std::fs::read_to_string(r.dir.path().join("state.json")).unwrap();
    assert!(state.contains("\"calls\":2"), "{state}");
}

#[test]
fn a_radius_over_1500_is_capped_and_no_stops_costs_one_call() {
    let r = rig(NOW);
    r.web.queue(Ok(br#"{"stops": []}"#.to_vec()));
    let app = finder(&r);
    assert_eq!(find_stops(&app, 0.0, 0.0, 99_999).unwrap(), []);
    assert_eq!(app.calls_this_month(), 1);
    assert!(
        r.web.urls()[0].contains("lat=0.0&lon=0.0&max_distance=1500"),
        "{:?}",
        r.web.urls()
    );
}

#[test]
fn find_stops_cleans_what_the_api_says_before_it_can_reach_a_terminal() {
    let r = rig(NOW);
    r.web.queue(Ok(
        json!({"stops": [{"global_stop_id": "id\u{1b}\r\n", "stop_name": "Stop\u{1b}\r\n"}]})
            .to_string()
            .into_bytes(),
    ));
    r.web.queue(Ok(json!({"route_departures": [
        {"global_stop_id": "id\u{1b}\r\n", "route_short_name": "1\u{1b}\r\n"}]})
    .to_string()
    .into_bytes()));
    let found = find_stops(&finder(&r), 0.0, 0.0, 400).unwrap();
    assert_eq!(
        (found[0].name.as_str(), found[0].id.as_str()),
        ("Stop", "id")
    );
    assert_eq!(found[0].routes, ["1"]);
}

#[test]
fn find_stops_stops_when_the_months_calls_are_spent_and_never_leaks_the_key() {
    let r = rig(NOW);
    let cfg = TransitAppConfig {
        monthly_calls: 1,
        windows: Vec::new(),
        ..config(r.dir.path())
    };
    let app = TransitApp::new(cfg, r.web.clone(), r.clock.clone());
    r.web
        .queue(Ok(json!({"stops": [{"global_stop_id": "STM:1"}]})
            .to_string()
            .into_bytes()));
    let e = find_stops(&app, 1.0, 2.0, 400).unwrap_err();
    assert!(e.contains("monthly budget exhausted"), "{e}");
    assert_eq!(r.web.calls(), 1, "the second call was not made");
    // A refused key and an unreadable reply are said without the key.
    let r = rig(NOW);
    r.web.always(Err(WebError::Status(401)));
    let e = find_stops(&finder(&r), 1.0, 2.0, 400).unwrap_err();
    assert!(e.contains("401") && !e.contains("SECRET"), "{e}");
    let r = rig(NOW);
    r.web.always(Ok(b"<html>".to_vec()));
    assert!(
        find_stops(&finder(&r), 1.0, 2.0, 400)
            .unwrap_err()
            .contains("not JSON")
    );
}

#[test]
fn a_line_is_fitted_to_the_boards_slots() {
    // STM's text is cut to MAX_TEXT characters, which outside ASCII can be far more than the
    // 255 bytes the board keeps (up to 4 bytes each): the line is fitted by bytes, at a whole
    // character.
    let long = "€".repeat(MAX_TEXT);
    let line = line_json("1234", "alert", Some(&long));
    assert_eq!(line["id"], "123");
    let text = line["text"].as_str().unwrap();
    assert_eq!(text, "€".repeat(85)); // 3 bytes each: 255
    assert!(text.len() <= board_slots::TRANSIT_LINE_TEXT);
    let short = line_json("1", "normal", None);
    assert_eq!(short, json!({"id": "1", "status": "normal"}));
}
