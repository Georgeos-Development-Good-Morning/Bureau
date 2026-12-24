//! The shortcuts `config.toml` defines (`[[shortcuts]]`, at most 16) and the `config` message
//! that tells the board their ids, labels and icons. Targets stay on this computer.
//!
//! `read` is the one reader: the board, the shortcut runner, the settings window and
//! `bureau doctor` all go by what it says of an entry.

use serde_json::{Map, Value, json};

use crate::board_slots::{self, fit, takes_id};
use crate::protocol::Message;
use crate::text::printable;

pub const MAX_SHORTCUTS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutKind {
    Url,
    Keys,
    Command,
    App,
    Lock,
    /// Mutes the microphone, or unmutes it; the board marks the key while it is muted.
    Mic,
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
            "mic" => Self::Mic,
            _ => Self::Unknown,
        }
    }

    /// The kinds config.toml may name.
    const WRITTEN: &str = "url, keys, command, app, lock or mic";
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

/// One `[[shortcuts]]` table as it was read: what the settings window lists, whether or not the
/// board gets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// As written; empty when there is none.
    pub id: String,
    /// The id when there is no label.
    pub label: String,
    /// As written, also when it is no kind there is.
    pub kind: String,
    /// None: left out, and `note` says why.
    pub shortcut: Option<Shortcut>,
    /// What is wrong with it. Never its target: that can hold a key or a command line.
    pub note: Option<String>,
}

/// Every `[[shortcuts]]` table, in file order. Left out: one past the 16th, one with no `id` or
/// `kind` (both text), and one whose id the board can't take. A kind this companion doesn't know
/// is kept, with a note: the board shows the button and a tap answers "not supported".
pub fn read(rest: &toml::Table) -> Vec<Entry> {
    let Some(items) = rest.get("shortcuts").and_then(toml::Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .enumerate()
        .map(|(i, item)| entry(i, item))
        .collect()
}

fn entry(index: usize, item: &toml::Value) -> Entry {
    let n = index + 1;
    let empty = toml::Table::new();
    let t = item.as_table().unwrap_or(&empty);
    let text = |key: &str| t.get(key).and_then(toml::Value::as_str).map(str::to_owned);
    // For the window: a number where text belongs is still worth showing.
    let shown = |key: &str| match t.get(key) {
        Some(toml::Value::Integer(n)) => n.to_string(),
        _ => text(key).unwrap_or_default(),
    };
    let id = text("id").unwrap_or_default();
    let kind = text("kind");
    let left_out = if item.as_table().is_none() {
        Some(format!("shortcut {n}: not a table; it is left out"))
    } else if id.is_empty() {
        Some(format!(
            "shortcut {n}: it has no id (text in quotes); it is left out"
        ))
    } else if !takes_id(&id) {
        Some(format!(
            "shortcut {n} ({}): its id is over {} bytes or has control characters, which the board drops; it is left out",
            printable(&id, 32),
            board_slots::ID
        ))
    } else if kind.is_none() {
        Some(format!(
            "shortcut {n} ({}): it has no kind ({}); it is left out",
            printable(&id, 32),
            ShortcutKind::WRITTEN
        ))
    } else if index >= MAX_SHORTCUTS {
        Some(format!(
            "shortcut {n} ({}): the board takes {MAX_SHORTCUTS}; it is left out",
            printable(&id, 32)
        ))
    } else {
        None
    };
    let label = text("label");
    let shortcut = left_out.is_none().then(|| Shortcut {
        label: label.clone().unwrap_or_else(|| id.clone()),
        kind: ShortcutKind::parse(kind.as_deref().unwrap_or_default()),
        target: text("target").unwrap_or_default(),
        icon: text("icon").unwrap_or_default(),
        id: id.clone(),
    });
    let unknown = shortcut
        .as_ref()
        .filter(|s| s.kind == ShortcutKind::Unknown)
        .map(|_| {
            format!(
                "shortcut {n} ({}): its kind is not {}; a tap on it does nothing",
                printable(&id, 32),
                ShortcutKind::WRITTEN
            )
        });
    let id = shown("id");
    Entry {
        label: Some(shown("label"))
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| id.clone()),
        kind: shown("kind"),
        id,
        note: left_out.or(unknown),
        shortcut,
    }
}

/// PROTOCOL.md `config`: what the board's shortcut page shows (`read` left out the ids it can't
/// take). Label and icon are cut to `board_slots::SHORTCUT_LABEL`, so the message stays small
/// whatever `config.toml` holds. A microphone key says so (`shows`), so the board can mark it from
/// the `mic` message.
pub fn config_message(list: &[Shortcut]) -> Message {
    let shortcuts: Vec<Value> = list
        .iter()
        .map(|s| {
            let mut item = json!({
                "id": s.id,
                "label": fit(&s.label, board_slots::SHORTCUT_LABEL),
                "icon": fit(&s.icon, board_slots::SHORTCUT_LABEL),
            });
            if s.kind == ShortcutKind::Mic {
                item["shows"] = "mic".into();
            }
            item
        })
        .collect();
    let mut data = Map::new();
    data.insert("shortcuts".into(), Value::Array(shortcuts));
    Message::new("config", data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, parse};
    use serde_json::json;

    fn shortcuts(cfg: &Config) -> Vec<Shortcut> {
        cfg.shortcuts(&mut Vec::new())
    }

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
    fn only_a_microphone_key_says_what_it_shows() {
        let text = "[[shortcuts]]\nid = \"m\"\nkind = \"mic\"\n[[shortcuts]]\nid = \"l\"\nkind = \"lock\"\n";
        let m = config_message(&shortcuts(&parse(text).unwrap()));
        assert_eq!(m.data["shortcuts"][0]["shows"], json!("mic"));
        assert!(m.data["shortcuts"][1].get("shows").is_none());
    }

    #[test]
    fn config_fixtures_decode() {
        let dir = crate::manifest_dir!().join("../../../protocol/fixtures/config");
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
        let dir = crate::manifest_dir!().join("../../../protocol/fixtures/config");
        for entry in std::fs::read_dir(dir).unwrap() {
            let fixture = crate::protocol::Message::decode(
                &std::fs::read_to_string(entry.unwrap().path()).unwrap(),
            )
            .unwrap();
            for item in fixture.data["shortcuts"].as_array().unwrap() {
                let keys: Vec<&String> = item.as_object().unwrap().keys().collect();
                assert!(
                    keys.iter()
                        .all(|k| ["id", "label", "icon", "shows"].contains(&k.as_str())),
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
    fn every_entry_left_out_has_a_note_that_never_holds_its_target() {
        let long = "x".repeat(24);
        let fits = "x".repeat(23);
        let text = format!(
            r#"
[[shortcuts]]
id = "{fits}"
kind = "lock"
[[shortcuts]]
id = "{long}"
kind = "url"
target = "SECRET"
[[shortcuts]]
id = "a\u007fb"
kind = "url"
target = "SECRET"
[[shortcuts]]
id = 5
label = "Five"
kind = "url"
target = "SECRET"
[[shortcuts]]
id = "nokind"
target = "SECRET"
[[shortcuts]]
id = "odd"
kind = "teleport"
target = "SECRET"
"#
        );
        let cfg = parse(&text).unwrap();
        let mut notes = Vec::new();
        let sent = config_message(&cfg.shortcuts(&mut notes));
        let ids: Vec<&str> = sent.data["shortcuts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, [fits.as_str(), "odd"]);
        for (note, says) in notes.iter().zip([
            "shortcut 2 (xxxxxxxxxxxxxxxxxxxxxxxx): its id is over 23 bytes",
            "shortcut 3 (ab): its id is over 23 bytes or has control characters",
            "shortcut 4: it has no id (text in quotes)",
            "shortcut 5 (nokind): it has no kind",
            "shortcut 6 (odd): its kind is not url, keys, command, app, lock or mic; a tap",
        ]) {
            assert!(note.starts_with(says), "{note}");
        }
        assert_eq!(notes.len(), 5, "{notes:?}");
        assert!(!notes.join("").contains("SECRET"), "{notes:?}");
        assert!(!format!("{:?}", cfg.shortcut_entries()).contains("SECRET"));
        let five = &cfg.shortcut_entries()[3];
        assert_eq!((five.id.as_str(), five.label.as_str()), ("5", "Five"));
        assert!(five.shortcut.is_none());
    }

    #[test]
    fn the_seventeenth_is_listed_with_the_reason_it_is_left_out() {
        let many: String = (1..=18)
            .map(|i| format!("[[shortcuts]]\nid = \"s{i}\"\nkind = \"lock\"\n"))
            .collect();
        let entries = parse(&many).unwrap().shortcut_entries();
        assert_eq!(entries.len(), 18);
        assert!(entries[..16].iter().all(|e| e.note.is_none()));
        assert_eq!(
            entries[16].note.as_deref(),
            Some("shortcut 17 (s17): the board takes 16; it is left out")
        );
        assert!(entries[17].shortcut.is_none());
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
