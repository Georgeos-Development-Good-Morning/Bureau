//! The example messages in `protocol/fixtures/` and the mock board's checks agree.
//!
//! Each file there is one message as the companion sends it. The firmware's host tests put every
//! one through the board's parsers, and the simulator draws its screens from them. Here the check
//! for each type must find nothing wrong with any of them, so the readers hold one shape per
//! message. (This replaces the Python companion's `test_fixtures.py`.)

use std::collections::BTreeSet;
mod common;

use bureau_mock_board::board::decode;
use bureau_mock_board::checks::{CHECKS, check_for};
use common::{TOLERATED, files};

#[test]
fn every_message_type_has_examples_and_a_check() {
    let folders: BTreeSet<String> = files()
        .iter()
        .map(|(k, _)| k.split('/').next().unwrap().to_string())
        .collect();
    let checked: BTreeSet<String> = CHECKS.iter().map(|(k, _)| k.to_string()).collect();
    assert_eq!(
        folders, checked,
        "protocol/fixtures/<type>/ and CHECKS list the same types"
    );
}

#[test]
fn tolerated_fixtures_exist() {
    let names: Vec<String> = files().into_iter().map(|(k, _)| k).collect();
    for (key, _) in TOLERATED {
        assert!(names.iter().any(|n| n == key), "{key}");
    }
}

#[test]
fn every_fixture_is_a_message_the_board_accepts() {
    let all = files();
    assert!(all.len() > 50, "found {} fixtures", all.len());
    for (key, path) in all {
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.len() <= 16 * 1024, "{key}: over the text frame limit");
        let (kind, data) = decode(&raw).unwrap_or_else(|e| panic!("{key}: {e:?}"));
        assert_eq!(
            kind,
            key.split('/').next().unwrap(),
            "{key}: folder is the type"
        );
        let problems = check_for(&kind).unwrap()(&data);
        match TOLERATED.iter().find(|(k, _)| *k == key) {
            Some((_, want)) => assert!(
                !problems.is_empty() && problems.iter().all(|p| p.contains(want)),
                "{key}: {problems:?}"
            ),
            None => assert!(problems.is_empty(), "{key}: {problems:?}"),
        }
    }
}

#[test]
fn documented_unknown_statuses_have_examples() {
    // PROTOCOL.md documents `unknown` for transit lines and CI runs: both halves see one.
    let has = |kind: &str, key: &str| {
        files()
            .iter()
            .filter(|(k, _)| k.starts_with(kind))
            .any(|(_, p)| {
                let v: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
                v["data"][key]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|i| i["status"] == "unknown"))
            })
    };
    assert!(has("transit/", "lines"));
    assert!(has("github/", "ci"));
}
