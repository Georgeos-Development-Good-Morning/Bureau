//! `[claude]`: whether the agent sessions are followed, which lights flash and when, and what else
//! is read on this computer. Read here without touching the disk; `ClaudeConfig::from_config`
//! turns it into folders.

use crate::claude_tracker::State;

/// The states a light can flash for (`flash_on`), as they are written.
const FLASH_STATES: &str = "permission, question or input";

#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeSection {
    /// Only a boolean `true` turns it on (as Python's loader).
    pub enabled: bool,
    pub flash_lights: Vec<String>,
    pub flash_on: Vec<State>,
    /// 0 to 100; 0: never, as with no `flash_lights`.
    pub usage_alert_pct: u32,
    pub done_delay_s: f64,
    /// On unless `token_stats = false`.
    pub token_stats: bool,
    /// On unless `usage_from_t3 = false`.
    pub usage_from_t3: bool,
    /// T3 Code's log folder, when it is not the usual one.
    pub t3_logs: Option<String>,
}

pub const DEFAULT_DONE_DELAY_S: f64 = 30.0;

impl Default for ClaudeSection {
    fn default() -> Self {
        Self {
            enabled: false,
            flash_lights: Vec::new(),
            flash_on: vec![State::Permission, State::Question, State::Input],
            usage_alert_pct: 0,
            done_delay_s: DEFAULT_DONE_DELAY_S,
            token_stats: true,
            usage_from_t3: true,
            t3_logs: None,
        }
    }
}

/// Reads `[claude]`. The notes come whether or not it is enabled: if they came only with
/// `enabled = true`, the settings window's switch would add one, and `config::edit` refuses a
/// change that does.
pub fn read(rest: &toml::Table, notes: &mut Vec<String>) -> ClaudeSection {
    let mut out = ClaudeSection::default();
    let Some(table) = rest.get("claude").and_then(toml::Value::as_table) else {
        return out;
    };
    let is = |key: &str, b: bool| table.get(key) == Some(&toml::Value::Boolean(b));
    out.enabled = is("enabled", true);
    out.token_stats = !is("token_stats", false);
    out.usage_from_t3 = !is("usage_from_t3", false);
    out.t3_logs = table
        .get("t3_logs")
        .and_then(toml::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    out.flash_lights = flash_lights(table, rest, notes);
    if let Some(v) = table.get("flash_on") {
        out.flash_on = flash_on(v, notes);
    }
    if !out.flash_lights.is_empty() {
        let pct = match table.get("usage_alert_pct") {
            Some(toml::Value::Integer(n)) => *n,
            Some(toml::Value::Float(f)) if f.is_finite() => f.trunc() as i64,
            _ => 90,
        };
        out.usage_alert_pct = pct.clamp(0, 100) as u32;
    }
    out.done_delay_s = match table.get("done_delay_s") {
        Some(toml::Value::Integer(n)) => (*n as f64).clamp(0.0, 3600.0),
        Some(toml::Value::Float(f)) if f.is_finite() => f.clamp(0.0, 3600.0),
        _ => DEFAULT_DONE_DELAY_S,
    };
    out
}

/// The ids in `flash_lights` ("desk" means ["desk"]). One that names no light is kept (it does
/// nothing) and noted: that is a typing mistake, or a group, which can't flash.
fn flash_lights(table: &toml::Table, rest: &toml::Table, notes: &mut Vec<String>) -> Vec<String> {
    let ids: Vec<String> = match table.get("flash_lights") {
        None => Vec::new(),
        Some(toml::Value::String(s)) if s.is_empty() => Vec::new(),
        Some(toml::Value::String(s)) => vec![s.clone()],
        Some(toml::Value::Array(items)) => {
            let ids: Vec<String> = items
                .iter()
                .filter_map(toml::Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            if ids.len() < items.len() {
                notes.push(
                    "[claude] flash_lights: an entry is not a light's id; it is left out".into(),
                );
            }
            ids
        }
        Some(_) => {
            notes.push(
                "[claude] flash_lights is not a light's id or a list of them; no light flashes"
                    .into(),
            );
            Vec::new()
        }
    };
    let lights = crate::lights::lights(rest).0;
    for id in &ids {
        if lights.iter().all(|l| &l.id != id) {
            notes.push(format!(
                "[claude] flash_lights names no light: {} (a group can't flash; name its lights)",
                crate::text::printable(id, 32)
            ));
        }
    }
    ids
}

fn flash_on(value: &toml::Value, notes: &mut Vec<String>) -> Vec<State> {
    let Some(items) = value.as_array() else {
        notes.push(format!(
            "[claude] flash_on is not a list of {FLASH_STATES}; no light flashes for a session"
        ));
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let state = item
                .as_str()
                .and_then(State::parse)
                .filter(|s| matches!(s, State::Permission | State::Question | State::Input));
            if state.is_none() {
                notes.push(format!(
                    "[claude] flash_on: {} is not {FLASH_STATES}; it is left out",
                    crate::text::printable(&item.to_string(), 32)
                ));
            }
            state
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::config::parse;

    fn notes(claude: &str) -> Vec<String> {
        let text = format!(
            "[[lights]]\nid = \"desk\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n\
             [[light_groups]]\nid = \"pair\"\nmembers = [\"desk\"]\n[claude]\n{claude}"
        );
        parse(&text).unwrap().notes()
    }

    #[test]
    fn what_can_not_flash_is_noted_and_a_good_section_says_nothing() {
        assert!(notes("enabled = true\n").is_empty());
        assert!(
            notes("flash_lights = \"desk\"\nflash_on = [\"permission\", \"input\"]\n").is_empty()
        );
        assert!(
            notes("flash_lights = []\nflash_on = []\n").is_empty(),
            "off on purpose"
        );
        for (claude, says) in [
            ("flash_lights = [\"lamp\"]\n", "names no light: lamp"),
            ("flash_lights = \"pair\"\n", "names no light: pair"),
            (
                "flash_lights = [\"desk\", 3]\n",
                "an entry is not a light's id",
            ),
            (
                "flash_lights = 3\n",
                "flash_lights is not a light's id or a list",
            ),
            ("flash_on = \"input\"\n", "flash_on is not a list"),
            (
                "flash_on = [\"input\", \"done\"]\n",
                "\"done\" is not permission",
            ),
            ("flash_on = [7]\n", "7 is not permission"),
        ] {
            let got = notes(claude);
            assert_eq!(got.len(), 1, "{claude}: {got:?}");
            assert!(got[0].contains(says), "{claude}: {got:?}");
        }
    }

    /// `config::edit` refuses a change that adds a note, so the notes must not wait for
    /// `enabled`: the settings window has to be able to turn Claude on.
    #[test]
    fn turning_claude_on_adds_no_note() {
        let off = notes("enabled = false\nflash_on = [\"nonsense\"]\n");
        assert_eq!(off.len(), 1);
        assert_eq!(off, notes("enabled = true\nflash_on = [\"nonsense\"]\n"));
    }
}
