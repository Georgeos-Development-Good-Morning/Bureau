//! The two small files the updates keep in the config folder, read one way.
//!
//! - `update-state.json` (the companion's own update): `{"skipped": "<version>"}`, the one
//!   version a person chose to skip (`companion_update::skip`).
//! - `updates-state.json` (firmware offers, written by the Python companion's offer loop):
//!   `{"declined": ["<tag>", ...], ...}`, the versions answered "Not now" (`updates::declined`).
//!
//! The names and formats are fixed: existing users' files must keep working. Each is a few dozen
//! bytes; one bigger than `LIMIT` is not ours and counts as no state, as does anything that is
//! not a JSON object.

use std::path::Path;

use serde_json::Value;

use crate::atomic;

/// The companion's own update: the skipped version.
pub const COMPANION_FILE: &str = "update-state.json";
/// Firmware offers: the declined versions.
pub const FIRMWARE_FILE: &str = "updates-state.json";
/// Either file holds a few versions; more than this isn't one of them.
pub const LIMIT: u64 = 16 * 1024;

/// The file `name` in `dir` as a JSON object, or an empty object when it is missing, too big,
/// not JSON or not an object.
pub fn read(dir: &Path, name: &str) -> Value {
    crate::text::read_capped(&dir.join(name), LIMIT)
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Default::default()))
}

/// Sets `key` to `value` in the file `name`, keeping its other keys, and replaces the file
/// atomically.
pub fn set(dir: &Path, name: &str, key: &str, value: Value) -> std::io::Result<()> {
    let mut state = read(dir, name);
    state[key] = value;
    atomic::write(&dir.join(name), state.to_string().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_garbage_or_too_big_is_no_state() {
        let dir = tempfile::tempdir().unwrap();
        for name in [COMPANION_FILE, FIRMWARE_FILE] {
            assert_eq!(read(dir.path(), name), serde_json::json!({}), "missing");
            for bad in ["garbage", "[1,2]", "\"x\"", ""] {
                std::fs::write(dir.path().join(name), bad).unwrap();
                assert_eq!(read(dir.path(), name), serde_json::json!({}), "{bad:?}");
            }
            let big = format!("{{\"pad\":\"{}\"}}", "x".repeat(LIMIT as usize));
            std::fs::write(dir.path().join(name), big).unwrap();
            assert_eq!(read(dir.path(), name), serde_json::json!({}), "too big");
        }
    }

    #[test]
    fn setting_a_key_keeps_the_others() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(COMPANION_FILE), r#"{"other": 1}"#).unwrap();
        set(dir.path(), COMPANION_FILE, "skipped", "0.4.0".into()).unwrap();
        assert_eq!(
            read(dir.path(), COMPANION_FILE),
            serde_json::json!({"other": 1, "skipped": "0.4.0"})
        );
        // A file that wasn't state is replaced by one that is.
        std::fs::write(dir.path().join(COMPANION_FILE), "[1]").unwrap();
        set(dir.path(), COMPANION_FILE, "skipped", "0.5.0".into()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join(COMPANION_FILE)).unwrap(),
            r#"{"skipped":"0.5.0"}"#,
            "the format on disk is unchanged"
        );
    }
}
