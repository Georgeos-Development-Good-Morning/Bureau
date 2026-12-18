//! **golden**: NowPlaying's payload equals what Python's `NowPlaying.to_payload` gives.
//! The recordings are frozen data from the Python companion 0.1.0; their script (`record.py`) was deleted in M4 step 7.

use bureau_core::testing::{assert_json_eq, golden_dir};
use bureau_providers::media::NowPlaying;
use serde_json::Value;

#[test]
fn payloads_match_python() {
    let text = std::fs::read_to_string(golden_dir().join("media.json")).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&text).unwrap();
    assert!(cases.len() >= 10);
    for case in cases {
        let got = NowPlaying::from_json(&case["input"]).to_payload();
        assert_json_eq(&Value::Object(got), &case["expected"]);
    }
}
