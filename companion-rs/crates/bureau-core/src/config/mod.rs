//! config.toml: the one module that reads it and the one way to change it.
//!
//! `[board]` is read at load and a bad value there is an error (the companion can't start
//! without its board). Every other section is read by its own reader in this module (`github`,
//! `transit`, `updates`, `sites`, `claude`, `internet`; `[[lights]]` in `crate::lights`, `[[light_groups]]` and
//! `[light_board]` in `crate::light_layout`, `[[shortcuts]]` in `crate::shortcuts`): plain
//! functions, TOML in and a typed value plus notes out, no I/O and no secrets. A bad value there
//! turns that one feature off with a note (`Config::notes`, which `bureau doctor` shows), never
//! the whole companion. The assembly, the providers, the settings window's views and doctor all
//! read a section through the same reader, so they can't disagree about what it means.
//!
//! Writes go through `edit::edit` (lock, safe read, change, re-read with every reader, atomic
//! replace).

use std::path::Path;

pub mod claude;
pub mod countdowns;
pub mod edit;
pub mod github;
pub mod internet;
pub mod media;
pub mod sites;
pub mod transit;
pub mod updates;

pub const CONFIG_FILE: &str = "config.toml";
/// Biggest config.toml that is edited.
pub const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardConfig {
    pub host: String,
    pub tls_port: u16,
}

impl Default for BoardConfig {
    fn default() -> Self {
        Self {
            host: "bureau.local".into(),
            tls_port: 443,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Config {
    pub board: BoardConfig,
    /// Every table, `[board]` included; read only through the section readers below.
    rest: toml::Table,
}

/// Only the section names: the tables hold command lines, URLs with keys and calendar links.
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("board", &self.board)
            .field("sections", &self.sections())
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config.toml is not valid TOML: {0}")]
    Toml(String),
    #[error("config.toml: {key} {why}")]
    Invalid {
        key: &'static str,
        why: &'static str,
    },
    /// `[[light_groups]]` or `[light_board]`: the text names the entry at fault.
    #[error("config.toml: {0}")]
    Layout(String),
    #[error("couldn't read config.toml: {0}")]
    Io(#[from] std::io::Error),
}

fn port(table: &toml::Table, name: &'static str, default: u16) -> Result<u16, ConfigError> {
    match table.get(name.trim_start_matches("board.")) {
        None => Ok(default),
        // As lenient as Python's int(...): 8443, "8443" and 80.0 are all fine.
        Some(value) => {
            let number = match value {
                toml::Value::Integer(n) => Some(*n),
                toml::Value::String(s) => s.trim().parse::<i64>().ok(),
                toml::Value::Float(f) if f.fract() == 0.0 && f.abs() < 1e9 => Some(*f as i64),
                _ => None,
            };
            let Some(number) = number else {
                return Err(ConfigError::Invalid {
                    key: name,
                    why: "must be a number",
                });
            };
            u16::try_from(number)
                .ok()
                .filter(|p| *p > 0)
                .ok_or(ConfigError::Invalid {
                    key: name,
                    why: "must be a port number (1-65535)",
                })
        }
    }
}

/// What is wrong with `text`, for a person: the line and the parser's own general words. Never the
/// error's `Display`, which prints the line itself: config.toml holds calendar addresses whose
/// path is a secret, and this reaches the log, `doctor` and the settings window.
pub fn toml_fault(text: &str, message: &str, at: Option<std::ops::Range<usize>>) -> String {
    let before = at.and_then(|at| text.as_bytes().get(..at.start));
    match before {
        Some(b) => {
            let line = 1 + b.iter().filter(|c| **c == b'\n').count();
            format!("line {line}: {message}")
        }
        None => message.to_owned(),
    }
}

pub fn parse(text: &str) -> Result<Config, ConfigError> {
    let mut rest: toml::Table = text
        .parse()
        .map_err(|e: toml::de::Error| ConfigError::Toml(toml_fault(text, e.message(), e.span())))?;
    let board_table = match rest.remove("board") {
        None => toml::Table::new(),
        Some(toml::Value::Table(t)) => t,
        Some(_) => {
            return Err(ConfigError::Invalid {
                key: "board",
                why: "must be a table",
            });
        }
    };
    let defaults = BoardConfig::default();
    let host = match board_table.get("host") {
        None => defaults.host,
        Some(toml::Value::String(h)) if !h.trim().is_empty() && h.len() <= 253 => {
            h.trim().to_string()
        }
        Some(_) => {
            return Err(ConfigError::Invalid {
                key: "board.host",
                why: "must be a name or IP address",
            });
        }
    };
    let board = BoardConfig {
        host,
        tls_port: port(&board_table, "board.tls_port", defaults.tls_port)?,
    };
    rest.insert("board".into(), toml::Value::Table(board_table)); // kept whole, like every section
    crate::light_layout::of_rest(&rest).map_err(ConfigError::Layout)?;
    Ok(Config { board, rest })
}

impl Config {
    /// `[updates]`.
    pub fn updates(&self) -> updates::UpdatesConfig {
        updates::read(&self.rest)
    }

    /// `[github]`; None without the section. What it leaves out goes in `notes`.
    pub fn github(&self, notes: &mut Vec<String>) -> Option<github::GithubSection> {
        github::read(&self.rest, notes)
    }

    /// `[transit_app]` and `[transit]`; `TransitSection::source` says which one runs.
    pub fn transit(&self, notes: &mut Vec<String>) -> transit::TransitSection {
        transit::read(&self.rest, notes)
    }

    /// `[[sites]]`.
    pub fn sites(&self, notes: &mut Vec<String>) -> Vec<sites::Site> {
        sites::read(&self.rest, notes)
    }

    /// `[[lights]]` whose ids the board keeps, in file order, and why each other is left out.
    /// Whether each is usable is `crate::lights::check`'s to say.
    pub fn lights(&self) -> (Vec<crate::lights::LightConfig>, Vec<String>) {
        crate::lights::lights(&self.rest)
    }

    /// `[[light_groups]]` and `[light_board]` over the lights. `parse` refuses a file whose layout
    /// can't be read, so this is Err only for a `Config` that is not from it.
    pub fn light_layout(&self) -> Result<crate::light_layout::Layout, String> {
        crate::light_layout::of_rest(&self.rest)
    }

    /// The tables written in the file, `[board]` included, in name order.
    pub fn sections(&self) -> Vec<&str> {
        self.rest.keys().map(String::as_str).collect()
    }

    /// Whether `[name]` (or `[[name]]`) is written, whatever it holds.
    pub fn has_section(&self, name: &str) -> bool {
        self.rest.contains_key(name)
    }

    /// `[claude]`; off without the section.
    pub fn claude(&self, notes: &mut Vec<String>) -> claude::ClaudeSection {
        claude::read(&self.rest, notes)
    }

    /// `[media]`: lyrics are off without `lyrics = true`.
    pub fn media(&self, notes: &mut Vec<String>) -> media::MediaSection {
        media::read(&self.rest, notes)
    }

    /// `[countdowns]` and `[[countdowns.events]]`: the calendar feeds, the dates and how far
    /// ahead to look. What is left out goes in `notes`.
    pub fn countdowns(&self, notes: &mut Vec<String>) -> countdowns::CountdownsSection {
        countdowns::read(&self.rest, notes)
    }

    /// `[internet]`; off without the section.
    pub fn internet(&self, notes: &mut Vec<String>) -> internet::InternetSection {
        internet::read(&self.rest, notes)
    }

    /// The `[[shortcuts]]` the board is given, in file order. `crate::shortcuts::read` also has
    /// the entries left out (the settings window shows them).
    pub fn shortcuts(&self, notes: &mut Vec<String>) -> Vec<crate::shortcuts::Shortcut> {
        let entries = self.shortcut_entries();
        notes.extend(entries.iter().filter_map(|e| e.note.clone()));
        entries.into_iter().filter_map(|e| e.shortcut).collect()
    }

    /// Every `[[shortcuts]]` entry, with the note of each one left out (the settings window lists
    /// them all).
    pub fn shortcut_entries(&self) -> Vec<crate::shortcuts::Entry> {
        crate::shortcuts::read(&self.rest)
    }

    /// Everything the section readers had to say about this file, in section order: the
    /// features a bad value turned off and the entries left out. `bureau doctor` shows them,
    /// and `edit` refuses a change that adds one.
    pub fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        let (lights, skipped) = self.lights();
        notes.extend(skipped);
        notes.extend(crate::lights::usable(&lights).1);
        if let Ok(layout) = self.light_layout() {
            notes.extend(layout.notes());
        }
        self.github(&mut notes);
        self.transit(&mut notes);
        self.sites(&mut notes);
        self.claude(&mut notes);
        self.media(&mut notes);
        self.countdowns(&mut notes);
        self.internet(&mut notes);
        self.shortcuts(&mut notes);
        notes
    }
}

/// The config in `dir`, or the defaults when there is no config.toml yet.
pub fn load(dir: &Path) -> Result<Config, ConfigError> {
    match std::fs::read_to_string(dir.join(CONFIG_FILE)) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => parse(""),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every way of breaking the line of a secret address, read by each of the parsers whose
    /// error a person sees.
    #[test]
    fn a_broken_line_is_named_by_its_number_never_by_what_it_says() {
        let url = "https://calendar.example/private-SECRET/basic.ics";
        for broken in [
            format!("urls = [\"{url}]"),
            format!("urls = [{url}]"),
            format!("urls = {url}"),
            format!("urls = \"{url}\" \"{url}\""),
            format!("urls = \"\\q{url}\""),
            url.to_string(),
            format!("\"{url}\""),
            format!("urls = ['{url}'"),
            format!("\"{url}\" = 1\n\"{url}\" = 2"),
            format!("[\"{url}\"]\n[\"{url}\"]"),
            format!("[\"{url}\""),
            format!("a = 1\na.\"{url}\" = 2"),
        ] {
            let text = format!("# é\n[countdowns]\n{broken}\n");
            let mut said = vec![
                parse(&text).unwrap_err().to_string(),
                format!("{:?}", parse(&text).unwrap_err()),
            ];
            let hidden = crate::light_layout::apply_hidden(&text, "desk", true).unwrap_err();
            said.push(format!("{hidden:?}"));
            let (setting, checked) =
                crate::settings::validate("github.repos", &serde_json::json!(["me/repo"])).unwrap();
            let refused = crate::settings::apply(&text, setting, &checked).unwrap_err();
            said.push(format!("{refused:?}"));
            for said in said {
                assert!(!said.contains("SECRET"), "{broken}: {said}");
                assert!(!said.contains("calendar.example"), "{broken}: {said}");
                assert!(said.contains("line "), "{broken}: {said}");
            }
        }
        let e = parse("[board]\nhost = \"x\"\ntls_port = = 1\n").unwrap_err();
        assert!(e.to_string().contains("TOML: line 3: "), "{e}");
    }

    const FULL: &str = r#"
[board]
host = "192.168.1.27"
tls_port = 8443

[[shortcuts]]
id = "lock"
label = "Lock"
kind = "lock"

[transit_app]
hours = ["mon-fri 06:30-09:30"]
[[transit_app.stops]]
stop = "STM:101878"
route = "117"

[github]
repos = ["you/project"]

[[lights]]
id = "desk"
name = "Desk lamp"
kind = "govee"
device = "1F:80:C5:32:32:36:72:4E"

[claude]
enabled = true

[updates]
repo = "you/bureau"
"#;

    #[test]
    fn reads_board_and_keeps_the_rest() {
        let c = parse(FULL).unwrap();
        assert_eq!(
            c.board,
            BoardConfig {
                host: "192.168.1.27".into(),
                tls_port: 8443
            }
        );
        for key in [
            "shortcuts",
            "transit_app",
            "github",
            "lights",
            "claude",
            "updates",
        ] {
            assert!(c.has_section(key), "{key} was dropped");
        }
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(parse("").unwrap().board, BoardConfig::default());
    }

    #[test]
    fn ports_are_as_lenient_as_pythons_int() {
        let b = parse("[board]\ntls_port = 8443.0").unwrap().board;
        assert_eq!(b.tls_port, 8443);
        let b = parse("[board]\ntls_port = \"8080\"").unwrap().board;
        assert_eq!(b.tls_port, 8080);
        for bad in ["\"abc\"", "80.5", "0", "65536", "-1", "true"] {
            let e = parse(&format!("[board]\ntls_port = {bad}"))
                .unwrap_err()
                .to_string();
            assert!(e.contains("board.tls_port"), "{bad}: {e}");
        }
    }

    /// Keys older versions wrote or documented. Nothing reads them, so no value of theirs may
    /// stop the companion.
    #[test]
    fn keys_nothing_reads_any_more_load_whatever_they_hold() {
        for old in [
            "[board]\nport = 80\n",
            "[board]\nport = 70000\n",
            "[board]\nport = \"abc\"\n",
            "[updates]\nfirmware = false\ninterval_h = 6\ncompanion = true\nsigning_pubkey = \"k.pem\"\n",
            "[updates]\nfirmware = []\ninterval_h = \"x\"\n",
        ] {
            let c = parse(old).unwrap_or_else(|e| panic!("{old}: {e}"));
            assert_eq!(c.board, BoardConfig::default());
            assert!(c.notes().is_empty(), "{old}: {:?}", c.notes());
        }
    }

    #[test]
    fn bad_values_name_the_key() {
        let e = parse("[board]\ntls_port = 70000").unwrap_err().to_string();
        assert!(e.contains("board.tls_port"), "{e}");
        let e = parse("[board]\nhost = \"\"").unwrap_err().to_string();
        assert!(e.contains("board.host"), "{e}");
        assert!(parse("[board\n").is_err());
    }

    #[test]
    fn notes_gather_what_every_section_reader_left_out_and_a_good_file_has_none() {
        assert!(
            parse(FULL).unwrap().notes().is_empty(),
            "{:?}",
            parse(FULL).unwrap().notes()
        );
        let c = parse(
            "[[lights]]\nid = \"desk\"\nkind = \"govee\"\nip = \"lamp\"\n[light_board]\norder = [\"nope\"]\n[github]\nrepos = [\"not a repo\"]\n[transit_app]\nhours = \"whenever\"\n[[sites]]\nname = \"x\"\n[claude]\nflash_on = 1\n[media]\nlyrics = \"yes\"\n[countdowns]\nevents = 3\n[internet]\nenabled = \"yes\"\n[[shortcuts]]\nkind = \"lock\"\n",
        )
        .unwrap();
        let notes = c.notes();
        assert_eq!(
            notes.len(),
            10,
            "every section has said something: {notes:?}"
        );
        for (note, says) in notes.iter().zip([
            "light desk: its ip",
            "light_board.order",
            "[github] repos",
            "Transit app source is off",
            "[[sites]] entry 1",
            "[claude] flash_on",
            "[media] lyrics",
            "[countdowns] events",
            "[internet] enabled",
            "shortcut 1: it has no id",
        ]) {
            assert!(note.contains(says), "{note}");
        }
    }

    #[test]
    fn debug_shows_section_names_and_no_values() {
        let c = parse(
            "[[shortcuts]]
target = \"https://x.example/?key=SECRETVALUE\"
[calendar]
url = \"https://c.example/SECRETCAL\"
",
        )
        .unwrap();
        let text = format!("{c:?}");
        assert!(
            text.contains("shortcuts") && text.contains("calendar"),
            "{text}"
        );
        assert!(
            !text.contains("SECRET") && !text.contains("example"),
            "{text}"
        );
    }
}
