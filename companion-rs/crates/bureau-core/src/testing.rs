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
    crate::manifest_dir!().join("../../tests/golden")
}

/// The crate's folder, found when the test executable runs somewhere else than where it was
/// built: a Windows exe cross-built in WSL carries a `/mnt/c/...` path that Windows cannot
/// open, but it is run from `companion-rs/target/win/`, which is next to `crates/<name>`.
/// `compiled` is `env!("CARGO_MANIFEST_DIR")` (use the `manifest_dir!` macro).
pub fn manifest_dir(compiled: &str) -> std::path::PathBuf {
    let built = std::path::PathBuf::from(compiled);
    if built.exists() {
        return built;
    }
    if let (Ok(exe), Some(name)) = (std::env::current_exe(), built.file_name()) {
        for dir in exe.ancestors() {
            let candidate = dir.join("crates").join(name);
            if candidate.join("Cargo.toml").exists() {
                return candidate;
            }
        }
    }
    built
}

/// The folder of the crate this is written in, as `manifest_dir` finds it.
#[macro_export]
macro_rules! manifest_dir {
    () => {
        $crate::testing::manifest_dir(env!("CARGO_MANIFEST_DIR"))
    };
}
