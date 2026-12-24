//! What the settings window may change, and how (stage E2).
//!
//! The web view is the least trusted part of the tray app, so it gets a short fixed list of
//! settings, each with a type, and a single write-only door for secrets. Everything here is plain
//! functions with no UI in them: `app/src-tauri/src/commands.rs` only calls them.
//!
//! * `set_setting` edits `config.toml` with `toml_edit` through `config::edit`: the person's
//!   comments, key order and spacing survive, the file is replaced in one step, and the whole
//!   result is read again with every section reader before it is written, so a bad edit can
//!   never leave a file the companion refuses to start with.
//! * Secrets (`stm`, `transit`, `github`, `govee`; never the board token, which only pairing
//!   writes) go in the OS keychain and are never read back: no function here returns one.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use toml_edit::{DocumentMut, Item, Table, value};

use crate::config::edit::{EditError, IfMissing, edit};
use crate::config::{self, CONFIG_FILE, Config};
use crate::keyring::CredentialStore;
use crate::light_layout::{self, LayoutEdit};
use crate::secrets::{self, Secret, Secrets};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A name or address of at most 253 characters made of letters, digits, `.`, `-`, `_`, `:`.
    Host,
    /// An integer from 1 to 65535.
    Port,
    Bool,
    /// A list of at most `MAX_REPOS` GitHub repositories, each `owner/name`.
    Repos,
}

/// The most repositories the GitHub tab shows.
pub use crate::config::github::MAX_REPOS;
use crate::config::github::valid_repo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// `name` in `[table]` of config.toml.
    Config {
        table: &'static str,
        name: &'static str,
    },
    /// Not in the file: whether Windows starts the app at sign-in (the `Run` registry key).
    Autostart,
}

#[derive(Debug, Clone, Copy)]
pub struct Setting {
    pub key: &'static str,
    pub kind: Kind,
    pub place: Place,
}

const fn config_key(
    key: &'static str,
    table: &'static str,
    name: &'static str,
    kind: Kind,
) -> Setting {
    Setting {
        key,
        kind,
        place: Place::Config { table, name },
    }
}

/// The allow-list. Anything else (shortcuts, lights, calendars, command lines, the update
/// repository) is edited in the file by hand: a window that could set those could make the
/// companion run or fetch what the web view chose.
pub const SETTINGS: &[Setting] = &[
    config_key("board.host", "board", "host", Kind::Host),
    config_key("board.tls_port", "board", "tls_port", Kind::Port),
    config_key("claude.enabled", "claude", "enabled", Kind::Bool),
    config_key("github.repos", "github", "repos", Kind::Repos),
    Setting {
        key: "app.autostart",
        kind: Kind::Bool,
        place: Place::Autostart,
    },
];

pub fn find(key: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.key == key)
}

/// A value that passed its setting's rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    Text(String),
    Number(i64),
    Bool(bool),
    List(Vec<String>),
}

impl Checked {
    pub fn to_json(&self) -> Value {
        match self {
            Checked::Text(t) => Value::from(t.as_str()),
            Checked::Number(n) => Value::from(*n),
            Checked::Bool(b) => Value::from(*b),
            Checked::List(l) => Value::from(l.clone()),
        }
    }
}

/// Never holds the rejected value: the message goes back to the web view and into logs.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SettingError {
    #[error("{0} is not a setting that can be changed here")]
    Unknown(String),
    #[error("{key} {why}")]
    Invalid {
        key: &'static str,
        why: &'static str,
    },
    #[error("config.toml can't be edited: {0}")]
    File(String),
    /// A light layout the rules refuse; the text names the entry.
    #[error("{0}")]
    Refused(String),
    /// A light layout made from one the file no longer has.
    #[error("the lights' layout in config.toml changed since it was read")]
    StaleLayout,
}

fn invalid<T>(setting: &Setting, why: &'static str) -> Result<T, SettingError> {
    Err(SettingError::Invalid {
        key: setting.key,
        why,
    })
}

fn host_ok(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && h.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
}

/// The setting `key` and `value` as the web view sent them, checked against the allow-list.
pub fn validate(key: &str, v: &Value) -> Result<(&'static Setting, Checked), SettingError> {
    let setting = find(key).ok_or_else(|| SettingError::Unknown(printable_key(key)))?;
    let checked = match (setting.kind, v) {
        (Kind::Bool, Value::Bool(b)) => Checked::Bool(*b),
        (Kind::Bool, _) => return invalid(setting, "must be true or false"),
        (Kind::Port, Value::Number(n)) => match n.as_i64().filter(|p| (1..=65535).contains(p)) {
            Some(p) => Checked::Number(p),
            None => return invalid(setting, "must be a port number (1-65535)"),
        },
        (Kind::Port, _) => return invalid(setting, "must be a port number (1-65535)"),
        (Kind::Host, Value::String(s)) if host_ok(s.trim()) => Checked::Text(s.trim().to_string()),
        (Kind::Host, _) => return invalid(setting, "must be a name or IP address"),
        (Kind::Repos, Value::Array(items)) => {
            let mut repos: Vec<String> = Vec::new();
            for item in items {
                match item.as_str().map(str::trim) {
                    Some(r) if valid_repo(r) => {
                        if !repos.iter().any(|x| x == r) {
                            repos.push(r.to_string());
                        }
                    }
                    _ => return invalid(setting, "takes repositories written owner/name"),
                }
            }
            if repos.len() > MAX_REPOS {
                return invalid(setting, "takes at most 6 repositories");
            }
            Checked::List(repos)
        }
        (Kind::Repos, _) => return invalid(setting, "must be a list of owner/name"),
    };
    Ok((setting, checked))
}

/// The key under which the Board page sends the address: `{"host": ..., "tls_port": ...}`.
const BOARD: &str = "board";

/// What the web view asked to change, checked: one setting, or the board's host and port
/// together (`BOARD`). They are one address: saving the host and then refusing the port would
/// leave the companion looking for the board where it isn't.
pub fn validate_change(
    key: &str,
    v: &Value,
) -> Result<Vec<(&'static Setting, Checked)>, SettingError> {
    if key != BOARD {
        return validate(key, v).map(|c| vec![c]);
    }
    let part = |name| v.get(name).unwrap_or(&Value::Null);
    Ok(vec![
        validate("board.host", part("host"))?,
        validate("board.tls_port", part("tls_port"))?,
    ])
}

/// A key the web view sent, safe to put in a message.
fn printable_key(key: &str) -> String {
    crate::text::printable(key, 40)
}

/// What the file's list of repositories holds that the window never showed (one past the first
/// `MAX_REPOS`, one that isn't owner/name): the person didn't take it out, so it stays.
fn unshown_repos(old: &toml_edit::Array, saved: &[String]) -> Vec<toml_edit::Value> {
    let mut shown = 0;
    old.iter()
        .filter(|v| {
            let repo = v.as_str().filter(|r| valid_repo(r));
            if repo.is_some() && shown < MAX_REPOS {
                shown += 1;
                return false;
            }
            repo.is_none_or(|r| !saved.iter().any(|s| s == r))
        })
        .map(|v| {
            let mut v = v.clone();
            v.decor_mut().clear();
            v
        })
        .collect()
}

/// `text` (the file as it is, or "") with `setting` set to `checked`. Comments and layout are
/// kept; an existing value keeps its trailing comment. `Err` if the file isn't TOML or if
/// the section is not a table (whether the result loads is `config::edit`'s to check).
pub fn apply(text: &str, setting: &Setting, checked: &Checked) -> Result<String, SettingError> {
    let Place::Config { table, name } = setting.place else {
        return Err(SettingError::File(format!(
            "{} is not kept in config.toml",
            setting.key
        )));
    };
    let mut doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| {
        SettingError::File(config::toml_fault(text, e.message(), e.span()))
    })?;
    let new = match checked {
        Checked::Text(t) => value(t.as_str()),
        Checked::Number(n) => value(*n),
        Checked::Bool(b) => value(*b),
        Checked::List(items) => value(
            items
                .iter()
                .map(String::as_str)
                .collect::<toml_edit::Array>(),
        ),
    };
    let root = doc.as_table_mut();
    if !root.contains_key(table) {
        let mut t = Table::new();
        t.set_implicit(false);
        root.insert(table, Item::Table(t));
    }
    let section = root
        .get_mut(table)
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| SettingError::File(format!("[{table}] is not a table")))?;
    let mut new = new;
    if let (Kind::Repos, Checked::List(shown), Some(old)) = (
        setting.kind,
        checked,
        section.get(name).and_then(Item::as_array),
    ) && let Some(list) = new.as_array_mut()
    {
        for kept in unshown_repos(old, shown) {
            list.push(kept);
        }
    }
    match section.get_mut(name) {
        Some(item) => {
            // Keep the spacing and the comment at the end of the line.
            let mut item_value = new
                .into_value()
                .map_err(|_| SettingError::File("internal: not a value".into()))?;
            if let Some(old) = item.as_value() {
                *item_value.decor_mut() = old.decor().clone();
            }
            *item = Item::Value(item_value);
        }
        None => {
            section.insert(name, new);
        }
    }
    Ok(doc.to_string())
}

/// Checks and writes settings that live in config.toml, all of them or none, in one step
/// (`config::edit`).
pub fn write_config(
    dir: &Path,
    changes: &[(&'static Setting, Checked)],
) -> Result<(), SettingError> {
    edit(&dir.join(CONFIG_FILE), IfMissing::Empty, |text| {
        changes
            .iter()
            .try_fold(text.to_string(), |t, (setting, checked)| {
                apply(&t, setting, checked)
            })
    })
    .map(drop)
    .map_err(|e| match e {
        EditError::Change(e) => e,
        EditError::Io(why) | EditError::Invalid(why) => SettingError::File(why),
    })
}

/// The whole Lights layout the settings window wants (groups, order, hidden), checked with the
/// rules start-up uses, written into `[[light_groups]]` and `[light_board]` with `toml_edit`
/// (comments and the rest of the file kept) and parsed again before the file is replaced in one
/// step. The running companion picks it up when the caller restarts the runner.
///
/// `base` is the fingerprint of the layout the edit started from (`Layout::fingerprint`); None
/// writes whatever the file says. Any other layout there by now is `StaleLayout`.
pub fn set_light_layout(
    dir: &Path,
    edit: &LayoutEdit,
    base: Option<&str>,
) -> Result<(), SettingError> {
    light_layout::write_layout(&light_layout::config_path(dir), edit, base).map_err(|e| match e {
        light_layout::WriteError::Refused(why) => SettingError::Refused(why),
        e @ light_layout::WriteError::UnknownId => SettingError::Refused(e.to_string()),
        light_layout::WriteError::Stale => SettingError::StaleLayout,
        light_layout::WriteError::Io(why) => SettingError::File(why),
    })
}

/// What the settings window shows: every allow-listed setting with its effective value, and
/// nothing else from the file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SettingsView(pub serde_json::Map<String, Value>);

impl SettingsView {
    pub fn new(cfg: &Config, autostart: bool) -> Self {
        let mut map = serde_json::Map::new();
        for s in SETTINGS {
            let v = match s.place {
                Place::Autostart => Value::from(autostart),
                Place::Config { table, name } => match (table, name) {
                    ("board", "host") => Value::from(cfg.board.host.as_str()),
                    ("board", "tls_port") => Value::from(cfg.board.tls_port),
                    // as the companion reads them (`config::github`, `config::claude`)
                    ("claude", "enabled") => Value::from(cfg.claude(&mut Vec::new()).enabled),
                    ("github", "repos") => Value::from(
                        cfg.github(&mut Vec::new())
                            .map(|g| g.repos)
                            .unwrap_or_default(),
                    ),
                    _ => Value::Null,
                },
            };
            map.insert(s.key.to_string(), v);
        }
        Self(map)
    }
}

// ---- secrets --------------------------------------------------------------------------------

/// A value that must not be printed, logged or sent anywhere by accident: `Debug` and
/// `Serialize` both write `<redacted>`. It can be built from what the web view sent (it
/// deserializes) but no command returns one, and `expose` is called only where the value is
/// stored.
#[derive(Clone, PartialEq, Eq)]
pub struct Redacted<T>(T);

impl<T> Redacted<T> {
    pub fn new(value: T) -> Self {
        Self(value)
    }
    pub fn expose(&self) -> &T {
        &self.0
    }
}

impl<T> std::fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

impl<T> Serialize for Redacted<T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str("<redacted>")
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Redacted<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        T::deserialize(d).map(Redacted)
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SecretError {
    #[error("{0} is not a secret that can be set here")]
    Unknown(String),
    #[error("a key or token is 1 to 256 printable characters with no spaces")]
    Invalid,
    #[error("couldn't save it in the OS keychain: {0}")]
    Keychain(String),
}

const SECRET_MAX: usize = 256;

/// The names the window may set: the integrations' keys, never the board's token.
pub fn secret_names() -> impl Iterator<Item = &'static str> {
    secrets::SECRETS
        .iter()
        .map(|s| s.name)
        .filter(|n| *n != "token")
}

pub fn validate_secret(name: &str, value: &str) -> Result<&'static Secret, SecretError> {
    let secret = secrets::by_name(name)
        .filter(|s| s.name != "token")
        .ok_or_else(|| SecretError::Unknown(printable_key(name)))?;
    if value.len() > SECRET_MAX || !secrets::valid_token(value) {
        return Err(SecretError::Invalid);
    }
    Ok(secret)
}

/// Checks and stores a secret under the name the Python companion uses. Returns nothing.
pub fn save_secret<S: CredentialStore>(
    secrets: &Secrets<S>,
    name: &str,
    value: &Redacted<String>,
) -> Result<(), SecretError> {
    let secret = validate_secret(name, value.expose())?;
    secrets
        .save(secret, value.expose())
        .map_err(|e| SecretError::Keychain(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use crate::keyring::{Keyring, MemoryStore};
    use serde_json::json;

    const FILE: &str = "# my Bureau settings\n\n[board]\nhost = \"192.168.1.27\"   # the desk board\ntls_port = 8443\n\n# shortcuts below\n[[shortcuts]]\nid = \"lock\"\nlabel = \"Lock\"\nkind = \"lock\"\n\n[claude]\nenabled = true  # keep\n";

    fn set(text: &str, key: &str, v: Value) -> Result<String, SettingError> {
        let (s, c) = validate(key, &v)?;
        apply(text, s, &c)
    }

    #[test]
    fn a_light_layout_is_written_checked_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        let file = "# mine
[[lights]]
id = \"a\"
kind = \"govee\"
ip = \"10.0.0.1\"

[[lights]]
id = \"b\"
kind = \"govee\"
ip = \"10.0.0.2\"

[updates]
firmware = true # keep
";
        std::fs::write(&path, file).unwrap();
        let group = |members: &[&str]| light_layout::LightGroup {
            id: "pair".into(),
            name: "Pair".into(),
            members: members.iter().map(|m| m.to_string()).collect(),
        };
        let edit = LayoutEdit {
            groups: vec![group(&["a", "b"])],
            order: vec!["pair".into()],
            hidden: vec![],
        };
        set_light_layout(dir.path(), &edit, None).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("# mine") && text.contains("firmware = true # keep"),
            "{text}"
        );
        let cfg = config::parse(&text).unwrap();
        assert_eq!(cfg.light_layout().unwrap().groups, edit.groups);
        // the same rules as start-up: a refused layout leaves the file as it was
        let bad = LayoutEdit {
            groups: vec![group(&["a", "zz"])],
            ..LayoutEdit::default()
        };
        let err = set_light_layout(dir.path(), &bad, None).unwrap_err();
        assert!(
            matches!(&err, SettingError::Refused(m) if m.contains("zz")),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        // a window that sends nothing for a field means an empty one
        let sent: LayoutEdit = serde_json::from_value(json!({"order": ["b"]})).unwrap();
        set_light_layout(dir.path(), &sent, None).unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("light_groups")
        );
    }

    #[test]
    fn only_the_listed_keys_pass() {
        assert!(matches!(
            validate("shortcuts", &json!([])),
            Err(SettingError::Unknown(_))
        ));
        assert!(matches!(
            validate("updates.repo", &json!("x/y")),
            Err(SettingError::Unknown(_))
        ));
        assert!(matches!(
            validate("board.port", &json!(80)),
            Err(SettingError::Unknown(_))
        ));
        assert!(matches!(
            validate("", &json!(1)),
            Err(SettingError::Unknown(_))
        ));
    }

    #[test]
    fn every_listed_setting_takes_its_own_type_only() {
        let wrong = |kind: Kind| -> Vec<Value> {
            let mut all = vec![
                json!(null),
                json!([]),
                json!({}),
                json!(true),
                json!(1),
                json!(1.5),
                json!(""),
                json!("true"),
                json!("80"),
            ];
            let same = |v: &Value| match kind {
                Kind::Bool => v.is_boolean(),
                Kind::Port => v.is_i64() && v.as_i64().is_some_and(|n| (1..=65535).contains(&n)),
                Kind::Host => v.as_str().is_some_and(|s| !s.is_empty()),
                Kind::Repos => v.is_array(),
            };
            all.retain(|v| !same(v));
            all
        };
        for s in SETTINGS {
            let good = match s.kind {
                Kind::Bool => json!(true),
                Kind::Port => json!(443),
                Kind::Host => json!("bureau.local"),
                Kind::Repos => json!(["octo/cat"]),
            };
            assert!(validate(s.key, &good).is_ok(), "{}", s.key);
            for bad in wrong(s.kind) {
                assert!(validate(s.key, &bad).is_err(), "{} took {bad}", s.key);
            }
        }
    }

    #[test]
    fn ports_and_hosts_are_checked() {
        for p in [0, 65536, -1, 99999] {
            assert!(validate("board.tls_port", &json!(p)).is_err(), "{p}");
        }
        assert!(validate("board.tls_port", &json!("443")).is_err());
        assert!(validate("board.tls_port", &json!(65535)).is_ok());
        for h in [
            "a b",
            "x\ny",
            "x\"y",
            "evil.example/path",
            "a@b",
            "",
            "   ",
            "é.local",
        ] {
            assert!(validate("board.host", &json!(h)).is_err(), "{h:?}");
        }
        let long = "a".repeat(254);
        assert!(validate("board.host", &json!(long)).is_err());
        let (_, c) = validate("board.host", &json!("  Desk-1.local ")).unwrap();
        assert_eq!(c, Checked::Text("Desk-1.local".into()));
        assert!(validate("board.host", &json!("fe80::1")).is_ok());
    }

    #[test]
    fn repositories_are_owner_slash_name_at_most_six_and_unique() {
        let ok = |v: Value| validate("github.repos", &v).map(|(_, c)| c);
        assert_eq!(
            ok(json!([" octo/cat ", "a.b/c_d-e", "octo/cat"])),
            Ok(Checked::List(vec!["octo/cat".into(), "a.b/c_d-e".into()]))
        );
        assert_eq!(ok(json!([])), Ok(Checked::List(vec![])), "empty clears it");
        let six: Vec<String> = (0..6).map(|i| format!("o/r{i}")).collect();
        assert!(ok(json!(six)).is_ok());
        let seven: Vec<String> = (0..7).map(|i| format!("o/r{i}")).collect();
        assert!(ok(json!(seven)).is_err());
        for bad in [
            json!("octo/cat"),
            json!(["octo"]),
            json!(["octo/"]),
            json!(["/cat"]),
            json!(["a/b/c"]),
            json!(["../x"]),
            json!(["a/.."]),
            json!(["a b/c"]),
            json!(["a/b
c"]),
            json!(["https://github.com/a/b"]),
            json!(["a/b;rm"]),
            json!([1]),
            json!([null]),
            json!([["a/b"]]),
            json!(["\u{e9}/x"]),
            json!([format!("{}/x", "a".repeat(101))]),
        ] {
            assert!(ok(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_settings_view_shows_only_valid_repositories() {
        let cfg = config::parse(
            "[github]\nrepos = [\"octo/cat\", \"../x\", \"a b/c\", \"d/e\", \"f/g\", \"h/i\", \"j/k\", \"l/m\", \"n/o\"]\n",
        )
        .unwrap();
        assert_eq!(
            SettingsView::new(&cfg, false).0["github.repos"],
            json!(["octo/cat", "d/e", "f/g", "h/i", "j/k", "l/m"])
        );
    }

    #[test]
    fn repositories_are_written_as_a_list_and_read_back() {
        let out = set(
            "[github]
repos = [\"x/y\"]  # mine
",
            "github.repos",
            json!(["octo/cat", "a/b"]),
        )
        .unwrap();
        assert!(out.contains("# mine"), "{out}");
        let cfg = config::parse(&out).unwrap();
        assert_eq!(
            SettingsView::new(&cfg, false).0["github.repos"],
            json!(["octo/cat", "a/b"])
        );
        let out = set("", "github.repos", json!([])).unwrap();
        assert!(out.contains("[github]"), "{out}");
    }

    #[test]
    fn repositories_the_window_did_not_show_stay_in_the_file() {
        let file = "[github]\nrepos = [\"a/1\", \"a/2 typo\", 5, \"a/2\", \"a/3\", \"a/4\", \"a/5\", \"a/6\", \"a/7\", \"a/8\"]\n";
        let saved = |text: &str, v: Value| {
            let out = set(text, "github.repos", v).unwrap();
            let doc: toml::Table = out.parse().unwrap();
            let list = doc["github"]["repos"].as_array().unwrap().clone();
            (out, serde_json::to_value(list).unwrap())
        };
        // a/3 taken out: what is past the six and what is no repository stay, after the rest.
        let (out, list) = saved(file, json!(["a/1", "a/2", "a/4", "a/5", "a/6"]));
        assert_eq!(
            list,
            json!([
                "a/1", "a/2", "a/4", "a/5", "a/6", "a/2 typo", 5, "a/7", "a/8"
            ])
        );
        // The same list saved again changes nothing; one of the unshown typed in is not doubled.
        let now = SettingsView::new(&config::parse(&out).unwrap(), false).0["github.repos"].clone();
        assert_eq!(now, json!(["a/1", "a/2", "a/4", "a/5", "a/6", "a/7"]));
        assert_eq!(saved(&out, now).1.as_array().unwrap().len(), 9);
        let (_, list) = saved(file, json!(["a/7"]));
        assert_eq!(list, json!(["a/7", "a/2 typo", 5, "a/8"]));
    }

    #[test]
    fn errors_never_repeat_the_value() {
        let e = validate("board.host", &json!("SECRETVALUE with space"))
            .unwrap_err()
            .to_string();
        assert!(!e.contains("SECRET"), "{e}");
    }

    #[test]
    fn an_edit_keeps_comments_order_and_other_sections() {
        let out = set(FILE, "board.host", json!("10.0.0.5")).unwrap();
        assert_eq!(
            out,
            FILE.replace("\"192.168.1.27\"", "\"10.0.0.5\""),
            "only the one value changed, with its trailing comment"
        );
        let out = set(FILE, "claude.enabled", json!(false)).unwrap();
        assert!(out.contains("enabled = false  # keep"), "{out}");
        assert!(out.contains("# shortcuts below") && out.contains("[[shortcuts]]"));
    }

    #[test]
    fn a_missing_key_or_section_is_added() {
        let out = set("", "board.tls_port", json!(444)).unwrap();
        assert_eq!(config::parse(&out).unwrap().board.tls_port, 444);
        let out = set(
            "# note\n[board]\nhost = \"x\"\n",
            "board.tls_port",
            json!(444),
        )
        .unwrap();
        assert!(out.starts_with("# note\n"));
        assert_eq!(config::parse(&out).unwrap().board.tls_port, 444);
        let out = set(FILE, "github.repos", json!(["a/b"])).unwrap();
        assert!(
            out.contains("[github]") && out.contains("repos = [\"a/b\"]"),
            "{out}"
        );
        assert!(out.contains("# the desk board"));
    }

    #[test]
    fn a_file_that_is_not_toml_or_has_a_non_table_section_is_left_alone() {
        assert!(matches!(
            set("[board\n", "board.host", json!("x")),
            Err(SettingError::File(_))
        ));
        assert!(matches!(
            set("board = 3\n", "board.host", json!("x")),
            Err(SettingError::File(_))
        ));
    }

    #[test]
    fn inline_tables_are_edited_in_place() {
        let out = set(
            "claude = { enabled = true }\n",
            "claude.enabled",
            json!(false),
        )
        .unwrap();
        assert!(config::parse(&out).is_ok());
        assert!(out.contains("enabled = false"), "{out}");
    }

    /// A note the file already had must not stop the window's switches.
    #[test]
    fn a_setting_is_written_over_mistakes_made_by_hand_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        std::fs::write(
            &path,
            "[claude]\nflash_on = [\"nonsense\"]\nflash_lights = \"gone\"\n[[shortcuts]]\nkind = \"teleport\"\n",
        )
        .unwrap();
        let change = validate_change("claude.enabled", &json!(true)).unwrap();
        write_config(dir.path(), &change).unwrap();
        assert!(
            config::load(dir.path())
                .unwrap()
                .claude(&mut vec![])
                .enabled
        );
    }

    #[test]
    fn writes_the_file_atomically_and_creates_it() {
        let dir = tempfile::tempdir().unwrap();
        let change = validate_change("board.host", &json!("desk.local")).unwrap();
        write_config(dir.path(), &change).unwrap();
        let cfg = config::load(dir.path()).unwrap();
        assert_eq!(cfg.board.host, "desk.local");
        let path = dir.path().join(CONFIG_FILE);
        assert!(crate::private::is_owner_only(&path).unwrap());
        std::fs::write(dir.path().join(CONFIG_FILE), FILE).unwrap();
        let change = validate_change("claude.enabled", &json!(false)).unwrap();
        write_config(dir.path(), &change).unwrap();
        let text = std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap();
        assert_eq!(text, FILE.replace("enabled = true", "enabled = false"));
        assert!(crate::private::is_owner_only(&path).unwrap());
        // no temporary file is left behind (the lock file stays, empty, beside the config)
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n != "config.toml.lock")
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
    }

    #[test]
    fn the_boards_host_and_port_are_saved_together_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        std::fs::write(&path, FILE).unwrap();
        for bad in [
            json!({"host": "10.0.0.5", "tls_port": 0}),
            json!({"host": "10.0.0.5", "tls_port": null}),
            json!({"host": "10.0.0.5"}),
            json!({"host": "a b", "tls_port": 443}),
            json!({"tls_port": 443}),
            json!("10.0.0.5"),
        ] {
            assert!(validate_change("board", &bad).is_err(), "{bad}");
        }
        let good = json!({"host": "10.0.0.5", "tls_port": 444});
        write_config(dir.path(), &validate_change("board", &good).unwrap()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            FILE.replace("192.168.1.27", "10.0.0.5")
                .replace("8443", "444"),
            "both changed, the comments kept"
        );
    }

    #[test]
    fn a_broken_file_is_not_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), "[board\n").unwrap();
        let change = validate_change("board.host", &json!("x")).unwrap();
        assert!(write_config(dir.path(), &change).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap(),
            "[board\n"
        );
    }

    #[test]
    fn the_view_has_only_the_listed_keys_with_their_effective_values() {
        let cfg = config::parse(
            "[board]\nhost = \"h\"\n[claude]\nenabled = true\n[calendar]\nurl = \"https://c.example/SECRETCAL\"\n",
        )
        .unwrap();
        let view = SettingsView::new(&cfg, true);
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(
            json,
            json!({"board.host":"h","board.tls_port":443,
                   "claude.enabled":true,"github.repos":[],"app.autostart":true})
        );
        assert!(!json.to_string().contains("SECRETCAL"));
    }

    #[test]
    fn claude_reads_as_on_only_for_a_boolean_true() {
        for (text, want) in [
            ("[claude]\nenabled = true\n", true),
            ("[claude]\nenabled = false\n", false),
            ("[claude]\nenabled = 1\n", false),
            ("[claude]\nenabled = \"yes\"\n", false),
            ("", false),
        ] {
            let view = SettingsView::new(&config::parse(text).unwrap(), false);
            assert_eq!(view.0["claude.enabled"], want, "{text:?}");
        }
    }

    #[test]
    fn secrets_are_write_only_and_never_the_board_token() {
        assert_eq!(
            secret_names().collect::<Vec<_>>(),
            ["stm", "transit", "github", "govee"]
        );
        let s = Secrets::new(
            Some(Keyring::new(
                MemoryStore::default(),
                secrets::KEYRING_SERVICE,
            )),
            |_| None,
        );
        let k = s.keyring().unwrap();
        save_secret(&s, "transit", &Redacted::new("abc123-DEF".into())).unwrap();
        assert_eq!(k.get("transit-app-api-key").unwrap().unwrap(), "abc123-DEF");
        for bad in ["", "has space", "new\nline", &"x".repeat(257), "é"] {
            assert_eq!(
                save_secret(&s, "stm", &Redacted::new(bad.into())),
                Err(SecretError::Invalid),
                "{bad:?}"
            );
        }
        assert!(k.get("stm-api-key").unwrap().is_none());
        assert!(matches!(
            save_secret(&s, "token", &Redacted::new("abc".into())),
            Err(SecretError::Unknown(_))
        ));
        assert!(k.get("board-token").unwrap().is_none());
        assert!(matches!(
            save_secret(&s, "nope", &Redacted::new("abc".into())),
            Err(SecretError::Unknown(_))
        ));
    }

    #[test]
    fn redacted_never_shows_its_value() {
        let r = Redacted::new("SENTINEL-1".to_string());
        assert_eq!(format!("{r:?}"), "<redacted>");
        assert_eq!(serde_json::to_string(&r).unwrap(), "\"<redacted>\"");
        #[derive(Debug, Serialize)]
        struct Holder {
            v: Redacted<String>,
        }
        let h = Holder { v: r.clone() };
        assert!(!format!("{h:?}").contains("SENTINEL"));
        assert!(!serde_json::to_string(&h).unwrap().contains("SENTINEL"));
        let back: Redacted<String> = serde_json::from_str("\"SENTINEL-2\"").unwrap();
        assert_eq!(back.expose(), "SENTINEL-2");
        assert!(
            validate_secret("github", "SENTINEL-2").is_ok(),
            "what the window sends passes the rule"
        );
    }
}
