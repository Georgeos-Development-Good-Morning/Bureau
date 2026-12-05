//! config.toml. M0 reads `[board]`; every other section is kept as it is (later milestones read
//! them) and is never an error, so the Python companion's file works unchanged.

use std::path::Path;

pub const CONFIG_FILE: &str = "config.toml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardConfig {
    pub host: String,
    pub port: u16,
    pub tls_port: u16,
}

impl Default for BoardConfig {
    fn default() -> Self {
        Self {
            host: "bureau.local".into(),
            port: 80,
            tls_port: 443,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Config {
    pub board: BoardConfig,
    pub rest: toml::Table,
}

/// Only the section names: the tables hold command lines, URLs with keys and calendar links.
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("board", &self.board)
            .field("sections", &self.rest.keys().collect::<Vec<_>>())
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

pub fn parse(text: &str) -> Result<Config, ConfigError> {
    let mut rest: toml::Table = text
        .parse()
        .map_err(|e: toml::de::Error| ConfigError::Toml(e.message().to_string()))?;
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
        port: port(&board_table, "board.port", defaults.port)?,
        tls_port: port(&board_table, "board.tls_port", defaults.tls_port)?,
    };
    rest.insert("board".into(), toml::Value::Table(board_table)); // kept whole, like every section
    crate::light_layout::of_rest(&rest).map_err(ConfigError::Layout)?;
    Ok(Config { board, rest })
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
firmware = true
"#;

    #[test]
    fn reads_board_and_keeps_the_rest() {
        let c = parse(FULL).unwrap();
        assert_eq!(
            c.board,
            BoardConfig {
                host: "192.168.1.27".into(),
                port: 80,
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
            assert!(c.rest.contains_key(key), "{key} was dropped");
        }
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(parse("").unwrap().board, BoardConfig::default());
    }

    #[test]
    fn ports_are_as_lenient_as_pythons_int() {
        let b = parse("[board]\nport = \"8080\"\ntls_port = 8443.0")
            .unwrap()
            .board;
        assert_eq!((b.port, b.tls_port), (8080, 8443));
        for bad in ["\"abc\"", "80.5", "0", "65536", "-1", "true"] {
            let e = parse(&format!("[board]\nport = {bad}"))
                .unwrap_err()
                .to_string();
            assert!(e.contains("board.port"), "{bad}: {e}");
        }
    }

    #[test]
    fn bad_values_name_the_key() {
        let e = parse("[board]\nport = 70000").unwrap_err().to_string();
        assert!(e.contains("board.port"), "{e}");
        let e = parse("[board]\nhost = \"\"").unwrap_err().to_string();
        assert!(e.contains("board.host"), "{e}");
        assert!(parse("[board\n").is_err());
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
