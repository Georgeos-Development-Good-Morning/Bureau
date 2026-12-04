//! The shortcuts `config.toml` defines (`[[shortcuts]]`, at most 16) and the `config` message
//! that tells the board their ids, labels and icons. Targets stay on this computer.

use serde_json::{Map, Value, json};

use crate::config::Config;
use crate::protocol::Message;
use crate::text::{clip_utf8, printable};

pub const MAX_SHORTCUTS: usize = 16;

/// PROTOCOL.md `config`: an id the board can show is at most 23 bytes, and a label is cut to 23.
pub const MAX_ID_BYTES: usize = 23;
pub const MAX_LABEL_BYTES: usize = 23;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutKind {
    Url,
    Keys,
    Command,
    App,
    Lock,
    /// A kind this companion doesn't know: listed, and answered with "not supported" when tapped.
    Unknown,
}

impl ShortcutKind {
    fn parse(s: &str) -> Self {
        match s {
            "url" => Self::Url,
            "keys" => Self::Keys,
            "command" => Self::Command,
            "app" => Self::App,
            "lock" => Self::Lock,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Shortcut {
    pub id: String,
    pub label: String,
    pub kind: ShortcutKind,
    /// A URL, key combo, command line or app. Never logged above debug, never sent to the board.
    pub target: String,
    pub icon: String,
}

/// `target` can hold a token (a URL with a key, a command line): it never prints.
impl std::fmt::Debug for Shortcut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shortcut")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("kind", &self.kind)
            .field("target", &"[target]")
            .field("icon", &self.icon)
            .finish()
    }
}

/// The first 16 `[[shortcuts]]` tables, minus any with no `id` or `kind` (Python refused the
/// whole file there; skipping one button is kinder and the log says which).
pub fn shortcuts(cfg: &Config) -> Vec<Shortcut> {
    let Some(Value::Array(items)) = cfg
        .rest
        .get("shortcuts")
        .map(|v| serde_json::to_value(v).unwrap_or_default())
    else {
        return Vec::new();
    };
    let text =
        |t: &Map<String, Value>, k: &str| t.get(k).and_then(Value::as_str).map(str::to_owned);
    items
        .iter()
        .take(MAX_SHORTCUTS)
        .enumerate()
        .filter_map(|(i, v)| {
            let t = v.as_object()?;
            let (Some(id), Some(kind)) = (text(t, "id").filter(|s| !s.is_empty()), text(t, "kind"))
            else {
                tracing::warn!("shortcut #{} has no id or kind: skipped", i + 1);
                return None;
            };
            Some(Shortcut {
                label: text(t, "label").unwrap_or_else(|| id.clone()),
                kind: ShortcutKind::parse(&kind),
                target: text(t, "target").unwrap_or_default(),
                icon: text(t, "icon").unwrap_or_default(),
                id,
            })
        })
        .collect()
}

/// PROTOCOL.md `config`: what the board's shortcut page shows. The board hides an id over 23
/// bytes or with control characters, so those are left out here (and logged); label and icon
/// are cut to 23 bytes, so the message stays small whatever `config.toml` holds.
pub fn config_message(list: &[Shortcut]) -> Message {
    let shortcuts: Vec<Value> = list
        .iter()
        .filter(|s| {
            let ok = s.id.len() <= MAX_ID_BYTES && !s.id.chars().any(char::is_control);
            if !ok {
                tracing::warn!(
                    "shortcut {} has an id the board cannot show (over {MAX_ID_BYTES} bytes or a control character): not sent",
                    printable(&s.id, 32)
                );
            }
            ok
        })
        .map(|s| {
            json!({
                "id": s.id,
                "label": clip_utf8(&s.label, MAX_LABEL_BYTES),
                "icon": clip_utf8(&s.icon, MAX_LABEL_BYTES),
            })
        })
        .collect();
    let mut data = Map::new();
    data.insert("shortcuts".into(), Value::Array(shortcuts));
    Message::new("config", data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse;
    use serde_json::json;

    const TOML: &str = r#"
[[shortcuts]]
id = "vscode"
label = "VS Code"
kind = "app"
target = "code"
icon = "code"

[[shortcuts]]
id = "mute"
kind = "keys"
target = "ctrl+shift+m"

[[shortcuts]]
id = "lock"
label = "Lock"
kind = "lock"

[[shortcuts]]
label = "no id: skipped"
kind = "lock"

[[shortcuts]]
id = "odd"
kind = "teleport"
"#;

    #[test]
    fn reads_the_list_and_skips_what_has_no_id_or_kind() {
        let list = shortcuts(&parse(TOML).unwrap());
        let ids: Vec<&str> = list.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["vscode", "mute", "lock", "odd"]);
        assert_eq!(list[0].kind, ShortcutKind::App);
        assert_eq!(list[0].target, "code");
        assert_eq!(list[1].label, "mute", "the label defaults to the id");
        assert_eq!(list[1].icon, "");
        assert_eq!(
            list[3].kind,
            ShortcutKind::Unknown,
            "run later as: not supported"
        );
    }

    #[test]
    fn at_most_16_entries_are_read_before_any_is_skipped() {
        let many: String = (0..20)
            .map(|i| format!("[[shortcuts]]\nid = \"s{i}\"\nkind = \"lock\"\n"))
            .collect();
        assert_eq!(shortcuts(&parse(&many).unwrap()).len(), MAX_SHORTCUTS);
    }

    #[test]
    fn no_section_is_an_empty_list() {
        assert!(shortcuts(&parse("").unwrap()).is_empty());
        assert!(
            shortcuts(&parse("shortcuts = 5").unwrap()).is_empty(),
            "wrong type: none, not a crash"
        );
    }

    #[test]
    fn the_config_message_names_but_never_carries_targets() {
        let list = shortcuts(&parse(TOML).unwrap());
        let m = config_message(&list);
        assert_eq!(m.kind, "config");
        let sent = serde_json::Value::Object(m.data.clone());
        assert_eq!(
            sent["shortcuts"][0],
            json!({"id": "vscode", "label": "VS Code", "icon": "code"})
        );
        assert!(
            !m.encode().contains("ctrl+shift+m"),
            "a target is never sent to the board"
        );
        assert!(!m.encode().contains("target"), "no target field at all");
    }

    #[test]
    fn config_fixtures_decode() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../protocol/fixtures/config");
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).expect("protocol/fixtures/config exists") {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            let m = crate::protocol::Message::decode(&text).unwrap();
            assert_eq!(m.kind, "config");
            seen += 1;
        }
        assert!(seen >= 1);
    }

    #[test]
    fn a_message_we_build_has_the_shape_the_fixtures_have() {
        let built = config_message(&shortcuts(&parse(TOML).unwrap()));
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../protocol/fixtures/config");
        for entry in std::fs::read_dir(dir).unwrap() {
            let fixture = crate::protocol::Message::decode(
                &std::fs::read_to_string(entry.unwrap().path()).unwrap(),
            )
            .unwrap();
            for item in fixture.data["shortcuts"].as_array().unwrap() {
                let keys: Vec<&String> = item.as_object().unwrap().keys().collect();
                assert!(
                    keys.iter()
                        .all(|k| ["id", "label", "icon"].contains(&k.as_str())),
                    "{keys:?}"
                );
            }
        }
        for item in built.data["shortcuts"].as_array().unwrap() {
            assert!(
                item["id"].is_string() && item["label"].is_string() && item["icon"].is_string()
            );
        }
    }

    fn sc(id: &str, label: &str) -> Shortcut {
        Shortcut {
            id: id.into(),
            label: label.into(),
            kind: ShortcutKind::Lock,
            target: "secret-target".into(),
            icon: label.into(),
        }
    }

    #[test]
    fn sixteen_long_labels_are_cut_and_the_message_fits_a_frame() {
        let list: Vec<Shortcut> = (0..16)
            .map(|i| sc(&format!("s{i}"), &"é".repeat(5000)))
            .collect();
        let m = config_message(&list);
        let items = m.data["shortcuts"].as_array().unwrap();
        assert_eq!(items.len(), 16);
        for item in items {
            for k in ["label", "icon"] {
                let t = item[k].as_str().unwrap();
                assert!(t.len() <= 23 && t.chars().all(|c| c == 'é'), "{k}: {t:?}");
            }
        }
        assert!(m.encode().len() <= crate::protocol::MAX_TEXT_FRAME);
    }

    #[test]
    fn ids_the_board_would_hide_are_not_sent() {
        let list = vec![
            sc("ok", "A"),
            sc(&"x".repeat(23), "exactly 23"),
            sc(&"x".repeat(24), "too long"),
            sc("a\nb", "newline"),
            sc("a\u{7f}b", "delete"),
        ];
        let m = config_message(&list);
        let ids: Vec<&str> = m.data["shortcuts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["ok", "xxxxxxxxxxxxxxxxxxxxxxx"]);
    }

    #[test]
    fn debug_never_prints_the_target() {
        let text = format!("{:?}", sc("a", "A"));
        assert!(
            text.contains("[target]") && !text.contains("secret-target"),
            "{text}"
        );
        assert!(text.contains("id: \"a\""));
    }
}
