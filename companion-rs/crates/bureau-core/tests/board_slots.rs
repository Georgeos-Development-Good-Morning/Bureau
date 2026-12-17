//! The board's slots and the example messages agree.
//!
//! `protocol/fixtures/<type>/full-slots.json` carries a string of exactly each slot's limit. The
//! firmware's host tests check the board keeps every one whole (`firmware/tests/test_fixtures.c`,
//! `check_full_slots`); here each must be exactly as long as `bureau_core::board_slots` says, so
//! a buffer changed on one side and not the other fails one of the two. And every string any
//! example carries is either such a slot or listed as not one (`NOT_SLOTS`), so a new text field
//! can't go without a slot and a `full-slots.json` value.

use std::fs;
use std::path::PathBuf;

use bureau_core::board_slots::{self as slots, takes_id};
use serde_json::Value;

fn fixtures_dir() -> PathBuf {
    bureau_core::manifest_dir!().join("../../../protocol/fixtures")
}

/// (type, JSON pointer into `data`, the slot, an id the board names back).
const SLOTS: &[(&str, &str, usize, bool)] = &[
    ("lights", "/lights/0/id", slots::ID, true),
    ("lights", "/lights/0/name", slots::LIGHT_NAME, false),
    (
        "lights",
        "/lights/0/scenes/0/name",
        slots::SCENE_NAME,
        false,
    ),
    ("lights", "/lights/0/scenes/0/id", slots::SCENE_ID, false),
    ("lights", "/all/0/id", slots::ID, true),
    ("lights", "/all/0/name", slots::LIGHT_NAME, false),
    ("config", "/shortcuts/0/id", slots::ID, true),
    ("config", "/shortcuts/0/label", slots::SHORTCUT_LABEL, false),
    ("claude", "/sessions/0/id", slots::AGENT_SESSION_ID, false),
    ("claude", "/sessions/0/project", slots::AGENT_PROJECT, false),
    ("claude", "/sessions/0/detail", slots::AGENT_DETAIL, false),
    ("claude", "/sessions/0/agent", slots::AGENT_NAME, false),
    (
        "claude",
        "/usage/seven_day_model/label",
        slots::AGENT_MODEL_LABEL,
        false,
    ),
    (
        "claude",
        "/tokens/models/0/name",
        slots::AGENT_TOKEN_MODEL,
        false,
    ),
    ("github", "/user", slots::GITHUB_USER, false),
    ("github", "/ci/0/repo", slots::GITHUB_REPO, false),
    ("github", "/repos/0/id", slots::GITHUB_REPO_ID, false),
    ("github", "/repos/0/name", slots::GITHUB_REPO, false),
    ("github", "/repos/0/prs/0/id", slots::GITHUB_PR_ID, false),
    (
        "github",
        "/repos/0/ci/branch_name",
        slots::GITHUB_BRANCH,
        false,
    ),
    (
        "github",
        "/repos/0/prs/0/title",
        slots::GITHUB_PR_TITLE,
        false,
    ),
    ("github", "/repos/0/release", slots::GITHUB_TAG, false),
    (
        "github",
        "/repos/0/firmware/latest",
        slots::GITHUB_TAG,
        false,
    ),
    (
        "github",
        "/repos/0/firmware/board",
        slots::GITHUB_TAG,
        false,
    ),
    (
        "transit",
        "/departures/0/route",
        slots::TRANSIT_ROUTE,
        false,
    ),
    (
        "transit",
        "/departures/0/label",
        slots::TRANSIT_LABEL,
        false,
    ),
    ("transit", "/lines/0/id", slots::TRANSIT_LINE_ID, false),
    ("transit", "/lines/0/text", slots::TRANSIT_LINE_TEXT, false),
    (
        "countdowns",
        "/events/0/title",
        slots::COUNTDOWN_TITLE,
        false,
    ),
    ("uptime", "/sites/0/name", slots::SITE_NAME, false),
    ("media", "/title", slots::MEDIA_TEXT, false),
    ("media", "/artist", slots::MEDIA_TEXT, false),
    ("lyrics", "/line", slots::LYRIC_LINE, false),
    ("lyrics", "/next", slots::LYRIC_LINE, false),
    ("action_result", "/error", slots::ACTION_ERROR, false),
];

/// Strings in the examples that are not text the board keeps in a slot: a word from a fixed set,
/// a date, a colour, or an echo the board compares with what it sent. (type, pointer, why.)
const NOT_SLOTS: &[(&str, &str, &str)] = &[
    ("action_result", "/id", "the board's own action id, echoed"),
    ("action_result", "/kind", "a word: the action's kind"),
    ("claude", "/sessions/0/state", "a word: the session's state"),
    (
        "config",
        "/shortcuts/0/shows",
        "a word: what state the key shows",
    ),
    ("countdowns", "/events/0/date", "a date, YYYY-MM-DD"),
    ("github", "/ci/0/status", "a word: CI state"),
    ("github", "/repos/0/ci/main", "a word: CI state"),
    ("github", "/repos/0/ci/branch", "a word: CI state"),
    ("github", "/repos/0/prs/0/ci", "a word: CI state"),
    ("github", "/repos/0/prs/0/review", "a word: review state"),
    ("github", "/weeks/0", "seven digits, one per day"),
    ("internet", "/test", "a word: what the speed test is doing"),
    ("media", "/repeat", "a word: off, all or one"),
    ("lights", "/lights/0/color", "a colour, #RRGGBB"),
    ("lights", "/lights/0/kind", "a word: light or scene"),
    (
        "lights",
        "/lights/0/link",
        "a word: why the state is unknown",
    ),
    (
        "lights",
        "/lights/0/via",
        "a word: how the light is reached",
    ),
    ("media", "/accent", "a colour, #RRGGBB"),
    ("transit", "/lines/0/status", "a word: the line's state"),
    ("uptime", "/sites/0/state", "a word: the site's state"),
];

/// Every string in `v`, as a JSON pointer with each array index read as 0 (the slot of a list's
/// items is the same for all of them).
fn string_pointers(v: &Value, at: &str, out: &mut Vec<String>) {
    match v {
        Value::String(_) => out.push(at.to_string()),
        Value::Array(items) => {
            for item in items {
                string_pointers(item, &format!("{at}/0"), out);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                string_pointers(item, &format!("{at}/{key}"), out);
            }
        }
        _ => {}
    }
}

/// `(type, path)` of every example message the companion sends (not `board/`, not `tls/`).
fn companion_examples() -> Vec<(String, PathBuf)> {
    let mut out = vec![];
    for dir in fs::read_dir(fixtures_dir()).unwrap() {
        let dir = dir.unwrap().path();
        let kind = dir.file_name().unwrap().to_str().unwrap().to_string();
        if !dir.is_dir() || kind == "tls" || kind == "board" {
            continue;
        }
        for file in fs::read_dir(&dir).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|e| e == "json") {
                out.push((kind.clone(), path));
            }
        }
    }
    out.sort();
    out
}

fn data_of(kind: &str) -> Value {
    let path = fixtures_dir().join(kind).join("full-slots.json");
    let raw = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let msg: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(msg["type"], kind, "{}", path.display());
    msg["data"].clone()
}

#[test]
fn every_full_slot_example_is_exactly_the_slots_limit() {
    for (kind, pointer, slot, is_id) in SLOTS {
        let data = data_of(kind);
        let text = data
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("{kind}{pointer}: missing"));
        assert_eq!(text.len(), *slot, "{kind}{pointer}: {text:?}");
        // A whole value, not cut: fitting it to its slot changes nothing.
        assert_eq!(slots::fit(text, *slot), text, "{kind}{pointer}");
        if *is_id {
            assert!(takes_id(text), "{kind}{pointer}: {text:?}");
            assert!(
                !takes_id(&format!("{text}x")),
                "{kind}{pointer}: one byte over"
            );
        }
    }
}

#[test]
fn every_full_slot_example_is_listed() {
    // A `full-slots.json` with no row here would check nothing on this side.
    for dir in fs::read_dir(fixtures_dir()).unwrap() {
        let dir = dir.unwrap().path();
        if dir.join("full-slots.json").exists() {
            let kind = dir.file_name().unwrap().to_str().unwrap().to_string();
            assert!(
                SLOTS.iter().any(|(k, ..)| *k == kind),
                "{kind}/full-slots.json"
            );
        }
    }
    // ...and every row's file exists.
    for (kind, ..) in SLOTS {
        assert!(
            fixtures_dir().join(kind).join("full-slots.json").exists(),
            "{kind}"
        );
    }
}

/// Sees only the fields some example carries: a text field with no example anywhere (today
/// `hello`'s `companion.computer`, slot `COMPUTER_NAME`, has no fixture folder) is outside it.
#[test]
fn every_text_field_in_the_examples_has_a_slot() {
    // A string any example carries is either text the board keeps (a row in SLOTS, so its
    // type's `full-slots.json` has a value of exactly its slot) or listed in NOT_SLOTS. A new
    // text field with neither fails here, before a companion can send more than the board keeps.
    let mut seen = std::collections::BTreeSet::new();
    let mut missing = vec![];
    for (kind, path) in companion_examples() {
        let msg: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let mut pointers = vec![];
        string_pointers(&msg["data"], "", &mut pointers);
        for pointer in pointers {
            let slot = SLOTS.iter().any(|(k, p, ..)| *k == kind && *p == pointer);
            let not = NOT_SLOTS
                .iter()
                .any(|(k, p, _)| *k == kind && *p == pointer);
            assert!(!(slot && not), "{kind}{pointer}: both a slot and not one");
            if !slot && !not {
                missing.push(format!("{kind}{pointer} ({})", path.display()));
            }
            seen.insert((kind.clone(), pointer));
        }
    }
    missing.sort();
    missing.dedup();
    assert!(
        missing.is_empty(),
        "text with no slot in board_slots.rs (or a NOT_SLOTS row): {missing:#?}"
    );
    // ...and no row is about a field no example has any more.
    for (kind, pointer, _) in NOT_SLOTS {
        assert!(
            seen.contains(&(kind.to_string(), pointer.to_string())),
            "NOT_SLOTS {kind}{pointer}: in no example"
        );
    }
}
