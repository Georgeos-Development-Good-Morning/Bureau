//! Text the way the Python mock board prints it, so the tests that read its lines (and a person
//! used to the old output) see the same shapes.

use serde_json::Value;

/// `json.dumps(value, ensure_ascii=False)`: `{"a": 1, "b": [1, 2]}`.
pub fn dumps(v: &Value) -> String {
    match v {
        Value::Array(a) => {
            let items: Vec<String> = a.iter().map(dumps).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(o) => {
            let items: Vec<String> = o
                .iter()
                .map(|(k, x)| format!("{}: {}", Value::from(k.as_str()), dumps(x)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
        other => other.to_string(),
    }
}

/// `str(value)` for what a message carried: text as it is, `None` for absent or null.
pub fn display(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        other => crate::checks::repr(other),
    }
}

/// `HH:MM:SS` (UTC: there is no timezone database in the workspace, and the lines are only read).
pub fn stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let day = secs % 86_400;
    format!("{:02}:{:02}:{:02}", day / 3600, day / 60 % 60, day % 60)
}

/// A coloured block for terminals that do 24-bit colour.
pub fn swatch(accent: &str) -> String {
    let at = |i: usize| u8::from_str_radix(&accent[i..i + 2], 16).unwrap_or(0);
    format!(
        "\x1b[48;2;{};{};{}m    \x1b[0m {accent}",
        at(1),
        at(3),
        at(5)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dumps_looks_like_pythons_json_dumps() {
        let v = json!({"line": "first line", "n": [1, 2.5, null, true], "o": {}});
        assert_eq!(
            dumps(&v),
            r#"{"line": "first line", "n": [1, 2.5, null, true], "o": {}}"#
        );
        assert_eq!(dumps(&json!("é\n")), "\"é\\n\"");
    }

    #[test]
    fn display_is_str_of_a_value() {
        assert_eq!(display(Some(&json!("bureau"))), "bureau");
        assert_eq!(display(None), "None");
        assert_eq!(display(Some(&json!(12))), "12");
    }
}
