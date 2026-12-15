//! **golden**: the Rust Transit app and STM sources read and shape things as the Python ones do
//! (recorded by a script that was deleted in M4 step 7): the same replies in, the same rows, lines, minutes, hours
//! and text out. The GTFS-realtime file is made by Python's protobuf library, so the field
//! numbers `gtfs.rs` reads are checked against an implementation that is not ours.

use bureau_core::testing::{assert_json_eq, golden_dir};
use bureau_core::text::strip_html;
use bureau_providers::gtfs::FeedMessage;
use bureau_providers::lenient::from_value;
use bureau_providers::localtime::{Wall, days_from_civil};
use bureau_providers::stm::{self, Status};
use bureau_providers::transit::*;
use prost::Message;
use serde_json::{Value, json};

fn load(name: &str) -> Value {
    let text = std::fs::read_to_string(golden_dir().join(name)).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn stops(v: &Value) -> Vec<AppStop> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let t = |k: &str| s[k].as_str().unwrap();
            AppStop::new(t("stop"), t("route"), t("label"))
        })
        .collect()
}

fn rows_json(rows: &[Row]) -> Value {
    rows.iter()
        .map(|r| json!({"route": r.route, "label": r.label, "times": r.times}))
        .collect()
}

fn departures_json(rows: &[Departure]) -> Value {
    rows.iter().map(departure_json).collect()
}

#[test]
fn transit_app_replies_shape_like_python() {
    let cases = load("transit_app.json");
    let cases = cases.as_array().unwrap();
    assert!(cases.len() >= 20);
    for case in cases {
        let (now, stops) = (case["now"].as_f64().unwrap(), stops(&case["stops"]));
        let rows = parse_departures(&from_value(&case["reply"]), &stops, now);
        assert_json_eq(&rows_json(&rows), &case["rows"]);
        let lines: Value = parse_lines(&from_value(&case["reply"]), now)
            .iter()
            .map(|l| {
                line_json(
                    &l.id,
                    if l.text.is_some() { "alert" } else { "normal" },
                    l.text.as_deref(),
                )
            })
            .collect();
        assert_json_eq(&lines, &case["lines"]);
        for step in case["countdown"].as_array().unwrap() {
            let got = countdown(
                &rows,
                step["at"].as_f64().unwrap(),
                step["age"].as_f64().unwrap(),
            );
            assert_json_eq(&departures_json(&got), &step["out"]);
        }
    }
}

fn naive(at: &Value) -> Wall {
    let n = |i: usize| at[i].as_i64().unwrap();
    Wall::from_secs(
        (days_from_civil(n(0), n(1) as u32, n(2) as u32) * 86_400 + n(3) * 3600 + n(4) * 60) as f64,
    )
}

#[test]
fn hours_and_the_call_interval_match_python() {
    let data = load("transit_hours.json");
    let windows = data["windows"].as_array().unwrap();
    assert!(windows.len() >= 15);
    for w in windows {
        let text = w["text"].as_str().unwrap();
        match parse_window(text) {
            Err(_) => assert_eq!(
                w["error"],
                json!(true),
                "{text:?} was accepted by Rust only... or refused by it"
            ),
            Ok(got) => {
                assert!(w.get("error").is_none(), "{text:?} is refused by Python");
                let days: Vec<u64> = (0..7).filter(|d| got.days & (1 << d) != 0).collect();
                assert_eq!(json!(days), w["days"], "{text:?}");
                assert_eq!(
                    (json!(got.start), json!(got.end)),
                    (w["start"].clone(), w["end"].clone())
                );
            }
        }
    }
    let commute = vec![
        parse_window("mon-fri 06:30-09:30").unwrap(),
        parse_window("mon-fri 15:30-18:30").unwrap(),
    ];
    let cfg = TransitAppConfig {
        windows: commute.clone(),
        ..TransitAppConfig::default()
    };
    for m in data["moments"].as_array().unwrap() {
        let wall = naive(&m["at"]);
        let near = |a: f64, b: &Value| {
            assert!(
                (a - b.as_f64().unwrap()).abs() < 1e-6,
                "{a} {b} at {}",
                m["at"]
            )
        };
        near(window_seconds_left(&commute, &wall), &m["commute"]);
        near(window_seconds_left(&[], &wall), &m["all_day"]);
        assert_eq!(
            json!(in_window(&commute, &wall)),
            m["in_commute"],
            "{}",
            m["at"]
        );
        assert_eq!(json!(in_window(&[], &wall)), m["in_empty"]);
        for (used, want) in [0, 700, 1449, 1450]
            .iter()
            .zip(m["interval"].as_array().unwrap())
        {
            match interval(&cfg, *used, &wall) {
                None => assert!(want.is_null(), "{used} at {}", m["at"]),
                Some(got) => near(got, want),
            }
        }
    }
}

/// Where `strip_html` is deliberately not Python's. The golden file is what the Python companion
/// says (the recordings are frozen), so each difference is pinned here instead, with
/// what Python says (`python`, as in the golden file) and what this one says (`rust`). A case
/// that is listed must still be in the golden file and still differ from it, so a listing can't
/// go stale; a case that differs and isn't listed fails.
///
/// 1. A `<` that cannot open a tag (not followed by a letter, `/`, `!` or `?`) is text, so
///    "Delay < 10 min" keeps its sentence. Python's regex drops it up to the next `>`: all of
///    "Alert <<<<..." but "Alert", and everything after a lone "<".
/// 2. Entities are decoded by the html-escape crate: a numeric reference that isn't a character
///    (`&#0;`, a surrogate, past U+10FFFF) is left as typed (Python: U+FFFD), and one for a C1
///    control (`&#150;`) is that control, which prints as nothing (Python: Windows-1252's dash).
struct Deliberate {
    input: String,
    max: u64,
    python: String,
    rust: String,
}

fn deliberate() -> Vec<Deliberate> {
    let lt = |n: usize| "<".repeat(n);
    let mut out = Vec::new();
    let mut case = |input: String, max: u64, python: &str, rust: String| {
        out.push(Deliberate {
            input,
            max,
            python: python.to_owned(),
            rust,
        });
    };
    // 1. "Alert " and 5000 less-than signs; 9000 of them alone (only 8192 characters are looked at).
    let alert = format!("Alert {}", lt(5000));
    case(
        alert.clone(),
        120,
        "Alert",
        format!("Alert {}\u{2026}", lt(113)),
    );
    case(
        alert.clone(),
        12,
        "Alert",
        format!("Alert {}\u{2026}", lt(5)),
    );
    case(lt(9000), 120, "", format!("{}\u{2026}", lt(119)));
    case(lt(9000), 12, "", format!("{}\u{2026}", lt(11)));
    case(lt(9000), 1, "", "\u{2026}".into());
    // 2. Numeric references that are not characters.
    let refs = "&#0; &#xD800; &#x110000; &#150;".to_string();
    let typed = "&#0; &#xD800; &#x110000;";
    case(
        refs.clone(),
        120,
        "\u{fffd} \u{fffd} \u{fffd} \u{2013}",
        typed.into(),
    );
    case(
        refs.clone(),
        12,
        "\u{fffd} \u{fffd} \u{fffd} \u{2013}",
        "&#0; &#xD80\u{2026}".into(),
    );
    out
}

#[test]
fn alert_text_is_stripped_like_python() {
    let cases = load("transit_html.json");
    let cases = cases.as_array().unwrap();
    assert!(cases.len() >= 40);
    let known = deliberate();
    let mut seen = 0;
    for c in cases {
        let (input, max) = (c["in"].as_str().unwrap(), c["max"].as_u64().unwrap());
        let got = strip_html(input, max as usize);
        match known.iter().find(|d| d.input == input && d.max == max) {
            None => assert_eq!(json!(got), c["out"], "{:?} (max {})", c["in"], c["max"]),
            Some(d) => {
                seen += 1;
                assert_eq!(
                    c["out"],
                    json!(d.python),
                    "the golden file says what Python says"
                );
                assert_ne!(d.python, d.rust, "this is listed as a difference");
                assert_eq!(
                    got,
                    d.rust,
                    "{:?} (max {})",
                    &input[..input.len().min(40)],
                    max
                );
            }
        }
    }
    assert_eq!(
        seen,
        known.len(),
        "every listed difference is a case of the golden file"
    );
}

#[test]
fn bus_departures_from_a_gtfs_realtime_file_match_python() {
    let bytes = std::fs::read(golden_dir().join("transit/stm_trip_updates.pb")).unwrap();
    let feed = FeedMessage::decode(bytes.as_slice()).unwrap();
    assert_eq!(
        feed.entity.len(),
        10,
        "trips, a vehicle and an alert: all read, the last two skipped"
    );
    assert!(feed.header.as_ref().unwrap().timestamp.is_some());
    let data = load("transit_stm.json");
    for case in data["departures"].as_array().unwrap() {
        let got =
            stm::parse_departures(&feed, &stops(&case["stops"]), case["now"].as_f64().unwrap());
        assert_json_eq(&departures_json(&got), &case["expected"]);
        // Read entity by entity and kept only for the configured stops, the answer is the same.
        let wanted = stops(&case["stops"]);
        let kept =
            bureau_providers::gtfs::read_feed(&bytes, &|id| wanted.iter().any(|s| s.stop == id))
                .unwrap();
        assert!(kept.entity.len() <= feed.entity.len());
        let again = stm::parse_departures(&kept, &wanted, case["now"].as_f64().unwrap());
        assert_json_eq(&departures_json(&again), &case["expected"]);
    }
}

#[test]
fn metro_status_matches_python() {
    let data = load("transit_stm.json");
    // The recordings in French are from when the companion had a language setting.
    let english = |c: &&Value| c["lang"] == "en";
    let cases: Vec<&Value> = data["status"]
        .as_array()
        .unwrap()
        .iter()
        .filter(english)
        .collect();
    assert!(cases.len() >= 6);
    for c in cases {
        let got: Value = stm::parse_status(&from_value(&c["data"]))
            .iter()
            .map(|l| match &l.status {
                Status::Normal => line_json(&l.id, "normal", None),
                Status::Alert(t) => line_json(&l.id, "alert", Some(t)),
                Status::Unknown => line_json(&l.id, "unknown", None),
            })
            .collect();
        assert_json_eq(&got, &c["expected"]);
    }
}
