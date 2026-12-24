//! STM: parsing, caching, staleness and the key, with a fake web and a clock the test moves.

use super::*;
use crate::gtfs::{
    FeedEntity, FeedHeader, StopTimeEvent, StopTimeUpdate, TripDescriptor, TripUpdate,
};
use crate::web::WebError;
use crate::web::fakes::{FakeClock, FakeWeb};
use prost::Message;
use serde_json::json;

const NOW: f64 = 1_800_000_000.0;

/// The tests write the status reply as a JSON value; this reads it the way the code reads a body.
fn parse_status(data: &serde_json::Value) -> Vec<StmLine> {
    super::parse_status(&crate::lenient::from_value(data))
}

fn stu(stop: &str, when: i64, arrival: bool) -> StopTimeUpdate {
    let event = || Some(StopTimeEvent { time: Some(when) });
    StopTimeUpdate {
        stop_id: Some(stop.into()),
        arrival: if arrival { event() } else { None },
        departure: if arrival { None } else { event() },
    }
}

fn feed(trips: Vec<(&str, Vec<StopTimeUpdate>)>, made: Option<u64>) -> Vec<u8> {
    FeedMessage {
        header: Some(FeedHeader { timestamp: made }),
        entity: trips
            .into_iter()
            .enumerate()
            .map(|(i, (route, updates))| FeedEntity {
                id: Some(i.to_string()),
                trip_update: Some(TripUpdate {
                    trip: Some(TripDescriptor {
                        route_id: Some(route.into()),
                    }),
                    stop_time_update: updates,
                }),
            })
            .collect(),
    }
    .encode_to_vec()
}

fn at(minutes: f64) -> i64 {
    (NOW + minutes * 60.0) as i64
}

fn stop(code: &str, route: &str, label: &str) -> AppStop {
    AppStop::new(code, route, label)
}

fn decoded(trips: Vec<(&str, Vec<StopTimeUpdate>)>) -> FeedMessage {
    FeedMessage::decode(feed(trips, None).as_slice()).unwrap()
}

#[test]
fn departures_count_whole_minutes_from_now() {
    let f = decoded(vec![
        (
            "24",
            vec![stu("52552", at(3.33), false), stu("99999", at(4.0), false)],
        ),
        ("24", vec![stu("52552", at(12.08), true)]), // only an arrival time
        ("24", vec![stu("52552", at(25.0), false)]),
        ("24", vec![stu("52552", at(40.0), false)]), // the 4th: more than fits
        ("24", vec![stu("52552", at(-1.5), false)]), // already gone
        ("105", vec![stu("52552", at(7.0), false)]), // another bus at the same stop
        ("80", vec![stu("51234", at(0.98), false)]),
    ]);
    let stops = [
        stop("52552", "24", "Sherbrooke O"),
        stop("51234", "", "Parc"),
        stop("50000", "55", "Nowhere"),
    ];
    let rows = parse_departures(&f, &stops, NOW);
    let got: Vec<(&str, &str, Vec<i64>)> = rows
        .iter()
        .map(|r| (r.route.as_str(), r.label.as_str(), r.minutes.clone()))
        .collect();
    assert_eq!(
        got,
        [
            ("24", "Sherbrooke O", vec![3, 12, 25]),
            ("80", "Parc", vec![0]),
            ("55", "Nowhere", vec![]),
        ]
    );
    // No route given: one row per bus seen at the stop, in order of the route text.
    let every = parse_departures(&f, &[stop("52552", "", "")], NOW);
    assert_eq!(
        every.iter().map(|r| r.route.as_str()).collect::<Vec<_>>(),
        ["105", "24"]
    );
    assert_eq!(every[0].label, "#52552", "no label: the stop's code");
}

#[test]
fn a_time_of_zero_or_far_away_is_not_a_departure() {
    let f = decoded(vec![(
        "1",
        vec![
            stu("s", 0, false),
            stu("s", at(130.0), false),
            stu("s", at(99.9), false),
        ],
    )]);
    let rows = parse_departures(&f, &[stop("s", "1", "x")], NOW);
    assert_eq!(rows[0].minutes, [99]);
}

#[test]
fn rows_are_capped_at_six() {
    let f = decoded(vec![("1", vec![stu("s", at(1.0), false)])]);
    let many: Vec<AppStop> = (0..9).map(|_| stop("s", "1", "x")).collect();
    assert_eq!(parse_departures(&f, &many, NOW).len(), 6);
}

fn alert(line: &str, en: &str, fr: Option<&str>) -> Value {
    json!({"informed_entities": [{"route_short_name": line}],
           "description_texts": [{"language": "fr", "text": fr.unwrap_or(en)}, {"language": "en", "text": en}]})
}

#[test]
fn status_is_normal_alert_or_unknown() {
    let data = json!({"alerts": [
        alert("1", "Normal métro service", Some("Service normal du métro")),
        alert("2", "<p>Service disruption between Berri-UQAM and Côte-Vertu.</p>",
              Some("Interruption de service entre Berri-UQAM et Côte-Vertu.")),
        alert("2", "A second, later message", None),
        alert("5", "Normal métro service", None),
        alert("24", "Bus 24 detour", None),
        {"informed_entities": [{"route_short_name": "4"}, {"stop_code": "10118"}],
         "description_texts": [{"language": "en", "text": "Elevator out of service"}]},
    ]});
    let en = parse_status(&data);
    let status: Vec<(&str, &Status)> = en.iter().map(|l| (l.id.as_str(), &l.status)).collect();
    assert_eq!(
        status,
        [
            ("1", &Status::Normal),
            (
                "2",
                &Status::Alert("Service disruption between Berri-UQAM and Côte-Vertu.".into())
            ),
            ("4", &Status::Unknown),
            ("5", &Status::Normal),
        ]
    );
    // French when STM sent nothing else
    let fr = parse_status(&json!({"alerts": [
        {"informed_entities": [{"route_short_name": "2"}],
         "description_texts": [{"language": "fr", "text": "Interruption de service"}]},
    ]}));
    assert_eq!(
        fr[1].status,
        Status::Alert("Interruption de service".into())
    );
}

#[test]
fn an_alert_wins_over_normal_and_long_text_is_cut() {
    let data = json!({"alerts": [alert("1", "Normal métro service", None), alert("1", &"x".repeat(300), None)]});
    let Status::Alert(text) = &parse_status(&data)[0].status else {
        panic!("an alert")
    };
    assert_eq!(text.chars().count(), 120);
    assert!(text.ends_with('…'));
}

#[test]
fn junk_status_is_four_unknowns() {
    for junk in [
        json!(null),
        json!([]),
        json!({}),
        json!({"alerts": null}),
        json!({"alerts": ["x", {}]}),
    ] {
        let lines = parse_status(&junk);
        assert_eq!(lines.len(), 4);
        assert!(lines.iter().all(|l| l.status == Status::Unknown), "{junk}");
    }
}

// ---- the source -----------------------------------------------------------------------------

/// Answers by address: the status JSON and the trip updates, each from what the test set; every
/// request is also kept in `web`.
struct ByUrl {
    web: Arc<FakeWeb>,
    status: Mutex<Result<Vec<u8>, WebError>>,
    trips: Mutex<Result<Vec<u8>, WebError>>,
}

impl WebGet for ByUrl {
    fn get(
        &self,
        url: &str,
        h: &[(&str, &str)],
        m: usize,
        t: Duration,
    ) -> Result<Vec<u8>, WebError> {
        let _ = self.web.get(url, h, m, t);
        let which = if url == STATUS_URL {
            &self.status
        } else {
            &self.trips
        };
        which.lock().unwrap().clone()
    }
}

fn status_body() -> Vec<u8> {
    json!({"alerts": [alert("1", "Normal metro service", None)]})
        .to_string()
        .into_bytes()
}

fn rig(metro: bool, stops: Vec<AppStop>) -> (StmTransit, Arc<ByUrl>, Arc<FakeClock>) {
    let web = Arc::new(ByUrl {
        web: FakeWeb::new(),
        status: Mutex::new(Ok(status_body())),
        trips: Mutex::new(Ok(feed(
            vec![("24", vec![stu("52552", at(5.0), false)])],
            Some(NOW as u64),
        ))),
    });
    web.web.always(Ok(vec![]));
    let clock = FakeClock::at(NOW);
    let cfg = StmConfig {
        api_key: Token::new("stm-KEY-123"),
        metro,
        stops,
    };
    (StmTransit::new(cfg, web.clone(), clock.clone()), web, clock)
}

#[test]
fn the_capability_needs_a_key_and_something_to_show() {
    let web: Arc<dyn WebGet> = FakeWeb::new();
    let make = |cfg: StmConfig| StmTransit::new(cfg, web.clone(), FakeClock::at(0.0)).available();
    let key = || Token::new("k");
    assert!(!make(StmConfig::default()));
    assert!(make(StmConfig {
        api_key: key(),
        ..Default::default()
    }));
    assert!(!make(StmConfig {
        api_key: key(),
        metro: false,
        ..Default::default()
    }));
    assert!(make(StmConfig {
        api_key: key(),
        metro: false,
        stops: vec![stop("1", "", "")],
    }));
}

#[test]
fn read_uses_both_feeds_and_caches_the_status() {
    let (stm, web, _clock) = rig(true, vec![stop("52552", "24", "Home")]);
    let first = stm.read();
    assert_eq!(first["lines"][0], json!({"id": "1", "status": "normal"}));
    assert_eq!(
        first["departures"],
        json!([{"route": "24", "label": "Home", "minutes": [5]}])
    );
    stm.read();
    let urls = web.web.urls();
    assert_eq!(
        urls.iter().filter(|u| *u == STATUS_URL).count(),
        1,
        "the status is cached for five minutes"
    );
    assert_eq!(urls.iter().filter(|u| *u == TRIPS_URL).count(), 2);
    let seen = web.web.seen.lock().unwrap().clone();
    assert!(
        seen.iter()
            .all(|s| s.headers == [("apiKey".to_string(), "stm-KEY-123".to_string())])
    );
    assert!(
        seen.iter().all(|s| !s.url.contains("KEY")),
        "the key is only ever in the header"
    );
    assert_eq!(seen[0].max_bytes, MAX_STATUS);
    assert_eq!(seen[1].max_bytes, MAX_TRIPS);
}

/// The board greys the buses by `age_s` (from 150 s): the metro status, asked for every five
/// minutes, must not make buses read this minute look old.
#[test]
fn the_age_is_the_buses_not_the_metro_status_between_its_calls() {
    let (stm, web, clock) = rig(true, vec![stop("52552", "24", "Home")]);
    for minute in 0..12 {
        let now = clock.now();
        *web.trips.lock().unwrap() = Ok(feed(vec![("24", vec![])], Some(now as u64)));
        let p = stm.read();
        assert!(p.contains_key("lines") && p.contains_key("departures"));
        assert_eq!(p.get("age_s"), None, "minute {minute}: read just now");
        clock.advance(60.0);
    }
    // The buses' service fails: their age counts, whatever the metro's is.
    *web.trips.lock().unwrap() = Err(WebError::Failed("down".into()));
    assert_eq!(stm.read()["age_s"], 60);
    clock.advance(60.0);
    assert_eq!(stm.read()["age_s"], 120);
}

#[test]
fn the_metro_alone_is_old_only_once_its_status_is_late() {
    let (stm, web, clock) = rig(true, vec![]);
    for _ in 0..11 {
        assert_eq!(stm.read().get("age_s"), None);
        clock.advance(60.0);
    }
    *web.status.lock().unwrap() = Err(WebError::Failed("down".into()));
    // Read last at 600 s (now 660): it is late from 361 s on.
    for (step, age) in [(0.0, None), (240.0, None), (60.0, None), (60.0, Some(420))] {
        clock.advance(step);
        let p = stm.read();
        assert!(p.contains_key("lines"), "the last good copy");
        assert_eq!(p.get("age_s").and_then(Value::as_i64), age);
    }
}

#[test]
fn the_status_is_kept_through_a_blip_and_backs_off() {
    let (stm, web, clock) = rig(true, vec![]);
    assert_eq!(stm.read()["lines"][0]["status"], "normal");
    *web.status.lock().unwrap() = Err(WebError::Failed("down".into()));
    for step in [301.0, 60.0, 30.0] {
        clock.advance(step);
        assert_eq!(
            stm.read()["lines"][0]["status"],
            "normal",
            "the last good copy"
        );
    }
    // ok, failed, retried after 60 s; then backed off to 120 s
    assert_eq!(web.web.calls(), 3);
    clock.advance(31.0 * 60.0);
    assert!(!stm.read().contains_key("lines"), "too old now");
}

#[test]
fn cached_departures_count_down_and_then_go() {
    let (stm, web, clock) = rig(false, vec![stop("52552", "24", "Home")]);
    assert_eq!(stm.read()["departures"][0]["minutes"], json!([5]));
    *web.trips.lock().unwrap() = Err(WebError::Failed("down".into()));
    clock.advance(120.0);
    assert_eq!(stm.read()["departures"][0]["minutes"], json!([3]));
    clock.advance(120.0);
    assert!(
        !stm.read().contains_key("departures"),
        "three minutes old: unknown, not zero"
    );
}

#[test]
fn a_stale_feed_is_never_shown_as_nothing_coming() {
    let (stm, web, clock) = rig(false, vec![stop("52552", "24", "Home")]);
    // The feed's own clock says it was made ten minutes ago: the server has stopped updating it.
    *web.trips.lock().unwrap() = Ok(feed(vec![("24", vec![])], Some(NOW as u64 - 600)));
    assert!(stm.read().is_empty(), "no reading at all");
    // A feed that is fresh but has nothing for the stop says so (empty minutes), as Python does.
    clock.advance(200.0);
    *web.trips.lock().unwrap() = Ok(feed(vec![("24", vec![])], Some(clock.now() as u64)));
    assert_eq!(
        stm.read()["departures"],
        json!([{"route": "24", "label": "Home", "minutes": []}])
    );
}

#[test]
fn a_feed_from_the_future_is_refused_and_a_clock_a_little_off_is_not() {
    let (stm, web, clock) = rig(false, vec![stop("52552", "24", "Home")]);
    *web.trips.lock().unwrap() = Ok(feed(vec![("24", vec![])], Some(NOW as u64 + 3600)));
    assert!(stm.read().is_empty(), "it would never grow stale");
    clock.advance(200.0);
    *web.trips.lock().unwrap() = Ok(feed(vec![("24", vec![])], Some(clock.now() as u64 + 60)));
    assert!(stm.read().contains_key("departures"));
}

#[test]
fn a_feed_with_far_too_many_times_for_a_stop_is_refused() {
    let trip = || ("24", vec![stu("52552", at(5.0), false); 1000]);
    let trips = crate::gtfs::MAX_KEPT / 1000;
    let full = feed((0..trips).map(|_| trip()).collect(), Some(NOW as u64));
    assert!(read_feed(&full, &only_52552).is_ok());
    let over = feed((0..=trips).map(|_| trip()).collect(), Some(NOW as u64));
    assert_eq!(
        read_feed(&over, &only_52552).unwrap_err(),
        crate::gtfs::FeedError::TooManyStopTimes
    );
}

/// A top-level `entity` field (number 2) holding `body`.
fn raw_entity(body: &[u8]) -> Vec<u8> {
    let mut out = vec![0x12];
    prost::encoding::encode_varint(body.len() as u64, &mut out);
    out.extend_from_slice(body);
    out
}

fn header_of(made: u64) -> Vec<u8> {
    FeedMessage {
        header: Some(FeedHeader {
            timestamp: Some(made),
        }),
        entity: vec![],
    }
    .encode_to_vec()
}

fn only_52552(stop: &str) -> bool {
    stop == "52552"
}

#[test]
fn only_the_configured_stops_are_kept_from_a_feed() {
    let bytes = feed(
        vec![
            (
                "24",
                vec![stu("52552", at(5.0), false), stu("99999", at(6.0), false)],
            ),
            ("55", vec![stu("99999", at(7.0), false)]),
            ("66", vec![]),
        ],
        Some(NOW as u64),
    );
    let kept = read_feed(&bytes, &only_52552).unwrap();
    assert_eq!(kept.header.unwrap().timestamp, Some(NOW as u64));
    assert_eq!(kept.entity.len(), 1, "one trip has the stop");
    let updates = &kept.entity[0]
        .trip_update
        .as_ref()
        .unwrap()
        .stop_time_update;
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].stop_id.as_deref(), Some("52552"));
}

#[test]
fn a_feed_of_many_empty_entities_is_refused_before_it_is_built() {
    let mut bytes = header_of(NOW as u64);
    for _ in 0..crate::gtfs::MAX_ENTITIES {
        bytes.extend(raw_entity(&[]));
    }
    assert!(
        read_feed(&bytes, &only_52552).is_ok(),
        "the cap itself is fine"
    );
    bytes.extend(raw_entity(&[]));
    assert_eq!(
        read_feed(&bytes, &only_52552).unwrap_err(),
        crate::gtfs::FeedError::TooManyEntities
    );
    // Four million of them (an 8 MiB body) are refused at the cap, not decoded.
    let many: Vec<u8> = std::iter::repeat_n([0x12u8, 0u8], 4_000_000)
        .flatten()
        .collect();
    assert_eq!(many.len(), 8_000_000);
    assert_eq!(
        read_feed(&many, &only_52552).unwrap_err(),
        crate::gtfs::FeedError::TooManyEntities
    );
}

#[test]
fn an_entity_over_the_cap_refuses_the_feed() {
    let big = vec![0u8; crate::gtfs::MAX_ENTITY_BYTES + 1];
    assert_eq!(
        read_feed(&raw_entity(&big), &only_52552).unwrap_err(),
        crate::gtfs::FeedError::EntityTooBig
    );
    // One at the cap that is not an entity is just malformed, not a reason to hold it in memory.
    let at_cap = vec![0xffu8; crate::gtfs::MAX_ENTITY_BYTES];
    assert_eq!(
        read_feed(&raw_entity(&at_cap), &only_52552).unwrap_err(),
        crate::gtfs::FeedError::Malformed
    );
}

#[test]
fn a_cut_short_or_odd_feed_is_malformed_and_unknown_fields_are_skipped() {
    let ok = feed(vec![("24", vec![stu("52552", at(5.0), false)])], Some(1));
    for cut in [1, 2, ok.len() - 1] {
        assert!(read_feed(&ok[..cut], &only_52552).is_err(), "cut at {cut}");
    }
    assert!(read_feed(b"not protobuf \xff\xff", &only_52552).is_err());
    // A group, and a length that runs past the end.
    assert!(read_feed(&[0x0b], &only_52552).is_err());
    assert!(read_feed(&[0x1a, 0x7f, 0x00], &only_52552).is_err());
    // Fields the reader doesn't know (a varint, a fixed64, a fixed32, bytes) are skipped.
    let mut with_extra = vec![
        0x20, 0x05, 0x29, 1, 2, 3, 4, 5, 6, 7, 8, 0x35, 1, 2, 3, 4, 0x1a, 0x02, 9, 9,
    ];
    with_extra.extend(&ok);
    let kept = read_feed(&with_extra, &only_52552).unwrap();
    assert_eq!(kept.entity.len(), 1);
}

#[test]
fn a_feed_with_no_time_or_no_body_is_a_failure_not_nothing_coming() {
    let (stm, web, clock) = rig(false, vec![stop("52552", "24", "Home")]);
    assert!(stm.read().contains_key("departures"));
    // No header at all, a header without a time, a time of zero, a feed with no header, no body.
    let route24 = || vec![("24", vec![stu("52552", at(5.0), false)])];
    for bad in [
        feed(route24(), None),
        feed(route24(), Some(0)),
        FeedEntity {
            id: Some("1".into()),
            trip_update: None,
        }
        .encode_to_vec(),
        Vec::new(),
    ] {
        *web.trips.lock().unwrap() = Ok(bad.clone());
        let failure = stm.fetch_departures(clock.now());
        assert!(failure.is_err(), "{bad:?}: unknown, not an empty row");
    }
    // The same through `read`: nothing is shown once the earlier reading is gone.
    clock.advance(200.0);
    *web.trips.lock().unwrap() = Ok(feed(route24(), Some(0)));
    assert!(!stm.read().contains_key("departures"));
    // A feed with a time still works.
    clock.advance(200.0);
    *web.trips.lock().unwrap() = Ok(feed(route24(), Some(clock.now() as u64)));
    assert!(stm.read().contains_key("departures"));
}

#[test]
fn a_route_from_the_feed_is_printable_and_fits_the_board() {
    let (stm, web, _c) = rig(false, vec![stop("52552", "", "")]);
    *web.trips.lock().unwrap() = Ok(feed(
        vec![("2[31m4-LONGROUTE", vec![stu("52552", at(5.0), false)])],
        Some(NOW as u64),
    ));
    let p = stm.read();
    let row = &p["departures"][0];
    assert_eq!(row["route"], "2[31m4-", "no control characters, 7 bytes");
    let label_stop = "x".repeat(60);
    let rows = parse_departures(
        &decoded(vec![("1", vec![stu(&label_stop, at(5.0), false)])]),
        &[stop(&label_stop, "1", "")],
        NOW,
    );
    assert_eq!(rows[0].label.len(), 39);
    let rows = parse_departures(
        &decoded(vec![]),
        &[stop("1", "é".repeat(30).as_str(), &"é".repeat(30))],
        NOW,
    );
    assert_eq!(rows[0].route, "ééé");
    assert_eq!(rows[0].label, "é".repeat(19));
}

#[test]
fn failing_parts_leave_the_payload_empty() {
    let (stm, web, _c) = rig(true, vec![stop("52552", "24", "Home")]);
    *web.status.lock().unwrap() = Err(WebError::Failed("no network".into()));
    *web.trips.lock().unwrap() = Ok(b"not protobuf \xff\xff".to_vec());
    assert!(stm.read().is_empty());
}

#[test]
fn a_refused_key_stops_every_call_after_one() {
    let (stm, web, clock) = rig(true, vec![stop("52552", "24", "Home")]);
    *web.status.lock().unwrap() = Err(WebError::Status(401));
    *web.trips.lock().unwrap() = Err(WebError::Status(401));
    assert!(stm.read().is_empty());
    let calls = web.web.calls();
    assert_eq!(
        calls, 1,
        "the second endpoint isn't tried either: it is the same key"
    );
    for _ in 0..5 {
        clock.advance(3600.0);
        stm.read();
    }
    assert_eq!(web.web.calls(), calls, "no retry storm");
}

#[test]
fn a_failing_or_refused_service_is_reported_without_the_key() {
    let (stm, web, clock) = rig(false, vec![stop("52552", "24", "Home")]);
    assert_eq!(stm.trouble(), None);
    *web.trips.lock().unwrap() = Err(WebError::Status(503));
    stm.read();
    let why = stm.trouble().expect("reported");
    assert!(why.contains("HTTP 503") && !why.contains("secret"), "{why}");
    *web.trips.lock().unwrap() = Ok(feed(
        vec![("24", vec![stu("52552", at(5.0), false)])],
        Some(NOW as u64),
    ));
    clock.advance(61.0);
    stm.read();
    assert_eq!(stm.trouble(), None, "working again");
    *web.trips.lock().unwrap() = Err(WebError::Status(401));
    clock.advance(10_000.0);
    stm.read();
    assert!(stm.trouble().is_some_and(|t| t.contains("refused")));
}

#[test]
fn a_server_error_is_retried_not_a_rejection() {
    let (stm, web, clock) = rig(false, vec![stop("52552", "24", "Home")]);
    *web.trips.lock().unwrap() = Err(WebError::Status(503));
    stm.read();
    clock.advance(61.0);
    stm.read();
    assert_eq!(web.web.calls(), 2);
}

#[test]
fn the_config_is_the_section_with_its_key() {
    let cfg =
        bureau_core::config::parse("[transit]\n[[transit.stops]]\nstop = 52552\nroute = 24\n")
            .unwrap();
    let section = cfg.transit(&mut Vec::new()).stm.unwrap();
    let mut notes = Vec::new();
    let c = StmConfig::from_section(section.clone(), Token::new("secret"), &mut notes);
    assert!(notes.is_empty());
    assert!(c.metro);
    assert_eq!(c.stops, [stop("52552", "24", "")]);
    // a section but no key: it says so
    StmConfig::from_section(section, Token::new(""), &mut notes);
    assert!(notes.iter().any(|n| n.contains("no STM key")), "{notes:?}");
}
