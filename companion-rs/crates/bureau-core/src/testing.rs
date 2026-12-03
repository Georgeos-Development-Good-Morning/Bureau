//! Helpers for tests in several crates (feature `testing`).

use serde_json::{Number, Value};

/// JSON with every number as f64, so `61` and `61.0` compare equal (Python writes
/// `61.0` for a float that is whole; the Rust side may write either). Object order never
/// matters to `Value`'s equality.
pub fn normalise(v: &Value) -> Value {
    match v {
        Value::Number(n) => {
            Number::from_f64(n.as_f64().unwrap_or(f64::NAN)).map_or(Value::Null, Value::Number)
        }
        Value::Array(a) => Value::Array(a.iter().map(normalise).collect()),
        Value::Object(o) => {
            Value::Object(o.iter().map(|(k, v)| (k.clone(), normalise(v))).collect())
        }
        other => other.clone(),
    }
}

#[track_caller]
pub fn assert_json_eq(got: &Value, want: &Value) {
    assert_eq!(
        normalise(got),
        normalise(want),
        "\n got: {got}\nwant: {want}"
    );
}

/// `protocol/fixtures`'s sibling for recorded Python outputs: `companion-rs/tests/golden`.
pub fn golden_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden")
}
