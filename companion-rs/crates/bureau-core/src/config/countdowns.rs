//! `[countdowns]`: the Agenda tab's dates: calendar feeds (`urls`), dates written in config.toml
//! (`[[countdowns.events]]`) and how far ahead to look (`days`). Anything wrong with an entry is
//! noted and the entry left out, and a note never says what an address is: it is a secret.

use jiff::civil::Date;

/// How far ahead to look, unless config.toml says.
pub const DEFAULT_DAYS: i64 = 90;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountdownsSection {
    /// Calendar addresses, as written (never printed).
    pub urls: Vec<String>,
    /// (title, date) from the config.
    pub events: Vec<(String, Date)>,
    /// How far ahead to look.
    pub days: i64,
}

impl Default for CountdownsSection {
    fn default() -> Self {
        Self {
            urls: Vec::new(),
            events: Vec::new(),
            days: DEFAULT_DAYS,
        }
    }
}

/// A date as config.toml gives it: a TOML date (or date-time, of which the date counts), or text
/// `2026-12-15` / `20261215`.
fn config_date(value: &toml::Value) -> Option<Date> {
    match value {
        toml::Value::Datetime(dt) => {
            let d = dt.date?;
            Date::new(
                i16::try_from(d.year).ok()?,
                i8::try_from(d.month).ok()?,
                i8::try_from(d.day).ok()?,
            )
            .ok()
        }
        toml::Value::String(s) => {
            let s = s.trim();
            if s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit()) {
                let n = |r: std::ops::Range<usize>| s[r].parse::<i16>().ok();
                Date::new(
                    n(0..4)?,
                    i8::try_from(n(4..6)?).ok()?,
                    i8::try_from(n(6..8)?).ok()?,
                )
                .ok()
            } else {
                s.parse::<Date>().ok().filter(|_| s.len() == 10)
            }
        }
        _ => None,
    }
}

/// The text of a TOML value (strings as they are), as Python's `str()` would show it.
fn text(value: &toml::Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

pub fn read(rest: &toml::Table, notes: &mut Vec<String>) -> CountdownsSection {
    let section = match rest.get("countdowns") {
        None => return CountdownsSection::default(),
        Some(toml::Value::Table(t)) => t,
        Some(_) => {
            notes.push("[countdowns] must be a table; nothing counts down".into());
            return CountdownsSection::default();
        }
    };
    let mut urls = Vec::new();
    match section.get("urls") {
        None => {}
        Some(toml::Value::Array(list)) => {
            for (i, entry) in list.iter().enumerate() {
                match entry.as_str().map(str::trim) {
                    Some(url) if !url.is_empty() => urls.push(url.to_owned()),
                    _ => notes.push(format!(
                        "[countdowns] urls entry {} is not an address; it is left out",
                        i + 1
                    )),
                }
            }
        }
        Some(_) => notes.push("[countdowns] urls must be a list of addresses".into()),
    }
    let mut events = Vec::new();
    let listed: &[toml::Value] = match section.get("events") {
        None => &[],
        Some(toml::Value::Array(list)) => list,
        Some(_) => {
            notes.push("[countdowns] events must be a list of [[countdowns.events]] tables".into());
            &[]
        }
    };
    for (i, entry) in listed.iter().enumerate() {
        let Some(entry) = entry.as_table() else {
            notes.push(format!(
                "[[countdowns.events]] entry {} is not a table; it is left out",
                i + 1
            ));
            continue;
        };
        let title = entry.get("title").map_or_else(|| "?".to_string(), text);
        match entry.get("date").and_then(config_date) {
            // the board needs a title to show
            Some(date) => events.push((if title.is_empty() { "?".into() } else { title }, date)),
            None => notes.push(format!("countdown {title:?} needs a date like 2026-12-15")),
        }
    }
    let days = match section.get("days") {
        None => DEFAULT_DAYS,
        Some(toml::Value::Integer(n)) => *n,
        Some(toml::Value::Float(f)) if f.is_finite() => f.trunc() as i64,
        Some(toml::Value::String(s)) if s.trim().parse::<i64>().is_ok() => {
            s.trim().parse().unwrap_or(DEFAULT_DAYS)
        }
        Some(_) => {
            notes.push(format!(
                "[countdowns] days must be a number; using {DEFAULT_DAYS}"
            ));
            DEFAULT_DAYS
        }
    };
    CountdownsSection { urls, events, days }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> (CountdownsSection, Vec<String>) {
        let mut notes = Vec::new();
        let section = read(&text.parse().unwrap(), &mut notes);
        (section, notes)
    }

    #[test]
    fn a_countdowns_section_that_is_not_a_table_is_noted() {
        let (s, notes) = said("countdowns = 3\n");
        assert_eq!(s, CountdownsSection::default());
        assert_eq!(notes.len(), 1, "{notes:?}");
    }

    #[test]
    fn events_that_are_not_a_list_of_tables_are_noted() {
        let (s, notes) = said("[countdowns]\nevents = 3\n");
        assert!(s.events.is_empty() && notes.len() == 1, "{notes:?}");
        let (s, notes) = said("[countdowns]\nevents = [3, \"x\"]\n");
        assert!(s.events.is_empty());
        assert_eq!(notes.len(), 2, "{notes:?}");
        let (s, notes) = said("[countdowns.events]\ntitle = \"a\"\ndate = 2026-12-15\n");
        assert!(
            s.events.is_empty() && notes.len() == 1,
            "a table, not a list: {notes:?}"
        );
    }

    #[test]
    fn a_url_that_is_not_an_address_is_left_out_and_never_quoted() {
        let secret = "https://calendar.example/private-SECRET/basic.ics";
        let (s, notes) = said(&format!(
            "[countdowns]\nurls = [\"{secret}\", 5, \"\", \"  \", [\"{secret}\"]]\n"
        ));
        assert_eq!(s.urls, [secret]);
        assert_eq!(notes.len(), 4, "{notes:?}");
        assert!(notes.iter().all(|n| !n.contains("SECRET")), "{notes:?}");
        let (s, notes) = said(&format!("[countdowns]\nurls = \"{secret}\"\n"));
        assert!(s.urls.is_empty() && notes.len() == 1);
        assert!(!notes[0].contains("SECRET"));
    }
}
