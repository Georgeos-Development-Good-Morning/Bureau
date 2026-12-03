//! The board's `diag` (PROTOCOL.md): the known fields, checked (app.py `clean_diag`).

use serde_json::{Map, Value};

use crate::text::printable;

fn number(v: Option<&Value>, low: f64, high: f64) -> Option<i64> {
    let n = v?.as_f64()?; // bools and strings are not numbers here
    (n.is_finite() && (low..=high).contains(&n)).then_some(n as i64)
}

/// Known fields only, in the order the Python companion writes `board-diag.json`.
pub fn clean_diag(data: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for key in ["firmware", "reset_reason"] {
        if let Some(Value::String(s)) = data.get(key) {
            out.insert(key.into(), printable(s, 32).into());
        }
    }
    for (key, low, high) in [
        ("uptime_s", 0.0, 4_294_967_296.0),
        ("lv_objects", 0.0, 1e6),
        ("rssi", -127.0, 0.0),
        ("httpd_stack_free", 0.0, 1e6),
    ] {
        if let Some(n) = number(data.get(key), low, high) {
            out.insert(key.into(), n.into());
        }
    }
    if let Some(Value::Object(heap)) = data.get("heap") {
        let mut clean = Map::new();
        for key in [
            "internal_free",
            "internal_min_free",
            "internal_largest",
            "psram_free",
            "psram_min_free",
        ] {
            if let Some(n) = number(heap.get(key), 0.0, 4_294_967_296.0) {
                clean.insert(key.into(), n.into());
            }
        }
        if !clean.is_empty() {
            out.insert("heap".into(), Value::Object(clean));
        }
    }
    out
}

/// The Wi-Fi signal in a cleaned `diag`.
pub fn rssi(clean: &Map<String, Value>) -> Option<i64> {
    clean.get("rssi").and_then(Value::as_i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn data(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn keeps_the_known_fields_checked() {
        let raw = data(json!({
            "firmware": "0.1.0\u{1b}[31m", "uptime_s": 3600, "rssi": -58, "lv_objects": 1075,
            "httpd_stack_free": 2100, "reset_reason": "poweron",
            "heap": {"internal_free": 61234, "psram_free": 6815744, "bogus": 1},
            "evil": "dropped"
        }));
        let clean = clean_diag(&raw);
        assert_eq!(
            Value::Object(clean.clone()),
            json!({
                "firmware": "0.1.0[31m", "reset_reason": "poweron", "uptime_s": 3600, "lv_objects": 1075,
                "rssi": -58, "httpd_stack_free": 2100,
                "heap": {"internal_free": 61234, "psram_free": 6815744}
            })
        );
        assert_eq!(rssi(&clean), Some(-58));
    }

    #[test]
    fn rejects_junk_numbers() {
        let clean = clean_diag(&data(
            json!({"rssi": 5, "uptime_s": -1, "lv_objects": true, "httpd_stack_free": "9", "heap": {"psram_free": 1e12}}),
        ));
        assert!(clean.is_empty(), "{clean:?}");
        assert_eq!(rssi(&clean), None);
    }
}
