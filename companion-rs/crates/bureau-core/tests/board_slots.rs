//! The board's slots and the example messages agree.
//!
//! `protocol/fixtures/<type>/full-slots.json` carries a string of exactly each slot's limit. The
//! firmware's host tests check the board keeps every one whole (`firmware/tests/test_fixtures.c`,
//! `check_full_slots`); here each must be exactly as long as `bureau_core::board_slots` says, so
//! a buffer changed on one side and not the other fails one of the two.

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
    ("github", "/user", slots::GITHUB_USER, false),
    ("github", "/ci/0/repo", slots::GITHUB_REPO, false),
    ("github", "/repos/0/name", slots::GITHUB_REPO, false),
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
    ("uptime", "/sites/0/name", slots::SITE_NAME, false),
    ("media", "/title", slots::MEDIA_TEXT, false),
    ("media", "/artist", slots::MEDIA_TEXT, false),
    ("lyrics", "/line", slots::LYRIC_LINE, false),
    ("lyrics", "/next", slots::LYRIC_LINE, false),
    ("action_result", "/error", slots::ACTION_ERROR, false),
];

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
