//! `[transit_app]` (the Transit app's API) and `[transit]` (STM's), read as Python's config.py
//! reads them, and the one rule for which of the two the Transit tab runs (`TransitSection::
//! source`), used by the assembly and the settings window alike. The keys are secrets: whether
//! each is saved is an input here, never looked up.

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// One stop of either source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppStop {
    /// The Transit app's global stop id ("STM:12345"), or STM's code on the stop's sign ("52552").
    pub stop: String,
    /// Route short name; empty = every route at that stop, one row each.
    pub route: String,
    /// Shown on the board; empty = the stop's name.
    pub label: String,
}

impl AppStop {
    pub fn new(stop: &str, route: &str, label: &str) -> Self {
        Self {
            stop: stop.into(),
            route: route.into(),
            label: label.into(),
        }
    }
}

/// Days of the week and minutes after midnight, local time; `end` is after `start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// Bit 0 = Monday ... bit 6 = Sunday.
    pub days: u8,
    pub start: u32,
    pub end: u32,
}

impl Window {
    /// Whether the window is open on `weekday` (0 = Monday).
    pub fn on(&self, weekday: u32) -> bool {
        self.days & (1 << weekday) != 0
    }
}

/// `[transit_app]`, usable.
#[derive(Debug, Clone, PartialEq)]
pub struct TransitAppSection {
    pub stops: Vec<AppStop>,
    /// Empty = all day, every day.
    pub windows: Vec<Window>,
    /// The hours as written ("mon-fri 06:30-09:30"), for the settings window.
    pub hours: Vec<String>,
    pub monthly_calls: u64,
    /// Left unspent for lookups and retries.
    pub reserve: u64,
    pub min_interval_s: f64,
    pub metro: bool,
}

impl Default for TransitAppSection {
    fn default() -> Self {
        Self {
            stops: Vec::new(),
            windows: Vec::new(),
            hours: Vec::new(),
            monthly_calls: 1500,
            reserve: 50,
            min_interval_s: 180.0,
            metro: true,
        }
    }
}

/// `[transit]`: STM's metro status and bus stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StmSection {
    pub metro: bool,
    /// `stop` is the code on the bus stop sign, e.g. "52552"; `route` the bus number (empty =
    /// every bus there); `label` what the board shows (empty = "#52552").
    pub stops: Vec<AppStop>,
}

impl Default for StmSection {
    fn default() -> Self {
        Self {
            metro: true,
            stops: Vec::new(),
        }
    }
}

/// Both sections. A `[transit_app]` that can't be used (wrong hours) is None here, with a note:
/// wrong hours must never turn into "all day", which would spend the month's calls in a day.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TransitSection {
    pub app: Option<TransitAppSection>,
    pub stm: Option<StmSection>,
}

/// What the Transit tab runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitSource {
    /// The Transit app's API: `[transit_app]` with stops and its key.
    App,
    /// STM's: `[transit]` with its key and the metro or a stop.
    Stm,
    None,
}

impl TransitSource {
    /// As the settings window says it.
    pub fn label(self) -> &'static str {
        match self {
            TransitSource::App => "Transit app",
            TransitSource::Stm => "STM",
            TransitSource::None => "none",
        }
    }
}

impl TransitSection {
    /// The source that runs, given whether each key is saved (`secrets::TRANSIT`, `secrets::
    /// STM`): the Transit app when it is set up, else STM's when it has something to show.
    pub fn source(&self, transit_key: bool, stm_key: bool) -> TransitSource {
        match (&self.app, &self.stm) {
            (Some(app), _) if transit_key && !app.stops.is_empty() => TransitSource::App,
            (_, Some(stm)) if stm_key && (stm.metro || !stm.stops.is_empty()) => TransitSource::Stm,
            _ => TransitSource::None,
        }
    }
}

/// A TOML value read as text, as Python's `str(x)` would for a scalar.
pub fn scalar_text(v: &toml::Value) -> Option<String> {
    match v {
        toml::Value::String(s) => Some(s.clone()),
        toml::Value::Integer(n) => Some(n.to_string()),
        toml::Value::Float(f) => Some(f.to_string()),
        toml::Value::Boolean(b) => Some(if *b { "True" } else { "False" }.to_string()),
        _ => None,
    }
}

/// `int(x)`: 1500, 1500.0 and "1500" all read as 1500.
fn lenient_int(v: &toml::Value) -> Option<i64> {
    match v {
        toml::Value::Integer(n) => Some(*n),
        toml::Value::Float(f) if f.is_finite() && f.abs() < 9e15 => Some(f.trunc() as i64),
        toml::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn lenient_float(v: &toml::Value) -> Option<f64> {
    match v {
        toml::Value::Integer(n) => Some(*n as f64),
        toml::Value::Float(f) if f.is_finite() => Some(*f),
        toml::Value::String(s) => s.trim().parse().ok().filter(|f: &f64| f.is_finite()),
        _ => None,
    }
}

/// `metro = ...` as Python's `bool()` of the few types that make sense; anything else is on.
fn metro(t: &toml::Table) -> bool {
    match t.get("metro") {
        None => true,
        Some(toml::Value::Boolean(b)) => *b,
        Some(toml::Value::Integer(n)) => *n != 0,
        Some(toml::Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `[[x.stops]]` tables of `stop`, `route`, `label`; one without a `stop` is left out (said in
/// `notes`).
pub fn read_stops(table: &toml::Table, section: &str, notes: &mut Vec<String>) -> Vec<AppStop> {
    let Some(toml::Value::Array(items)) = table.get("stops") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (n, item) in items.iter().enumerate() {
        let text = |t: &toml::Table, k: &str| t.get(k).and_then(scalar_text).unwrap_or_default();
        match item.as_table() {
            Some(t) if t.contains_key("stop") && !text(t, "stop").is_empty() => out.push(AppStop {
                stop: text(t, "stop"),
                route: text(t, "route"),
                label: text(t, "label"),
            }),
            _ => notes.push(format!(
                "[{section}] stop {}: it has no `stop`; it is left out",
                n + 1
            )),
        }
    }
    out
}

/// `[transit_app]`. `Ok(None)`: no such section. `Err`: it can't be used.
fn read_app(
    rest: &toml::Table,
    notes: &mut Vec<String>,
) -> Result<Option<TransitAppSection>, String> {
    let Some(section) = rest.get("transit_app") else {
        return Ok(None);
    };
    let Some(t) = section.as_table() else {
        return Err("[transit_app] is not a table".into());
    };
    let hours: Vec<&toml::Value> = match t.get("hours") {
        None => Vec::new(),
        Some(toml::Value::Array(a)) => a.iter().collect(),
        Some(one) => vec![one],
    };
    let (mut windows, mut written) = (Vec::new(), Vec::new());
    for h in hours {
        let text = scalar_text(h).ok_or_else(|| "transit hours must be text".to_string())?;
        windows.push(parse_window(&text)?);
        written.push(text);
    }
    let defaults = TransitAppSection::default();
    let monthly_calls = match t.get("monthly_calls") {
        None => defaults.monthly_calls,
        Some(v) => lenient_int(v).map_or_else(
            || {
                notes.push("[transit_app] monthly_calls is not a number; 1500 is used".into());
                defaults.monthly_calls
            },
            |n| n.max(1) as u64,
        ),
    };
    let reserve = match t.get("reserve") {
        None => defaults.reserve,
        Some(v) => lenient_int(v).map_or_else(
            || {
                notes.push("[transit_app] reserve is not a number; 50 is used".into());
                defaults.reserve
            },
            |n| n.max(0) as u64,
        ),
    };
    let min_interval_s = match t.get("min_interval_s") {
        None => defaults.min_interval_s,
        Some(v) => lenient_float(v).map_or_else(
            || {
                notes.push("[transit_app] min_interval_s is not a number; 180 is used".into());
                defaults.min_interval_s
            },
            |n| n.max(60.0),
        ),
    };
    Ok(Some(TransitAppSection {
        stops: read_stops(t, "transit_app", notes),
        windows,
        hours: written,
        monthly_calls,
        reserve,
        min_interval_s,
        metro: metro(t),
    }))
}

/// Both sections; what is wrong with them goes in `notes` (a `[transit_app]` that can't be used
/// is off, with a note saying why).
pub fn read(rest: &toml::Table, notes: &mut Vec<String>) -> TransitSection {
    let app = match read_app(rest, notes) {
        Ok(app) => app,
        Err(why) => {
            notes.push(format!("{why}; the Transit app source is off"));
            None
        }
    };
    // A `[transit]` that isn't a table is STM with its defaults, as before.
    let stm = rest.get("transit").map(|section| match section.as_table() {
        Some(t) => StmSection {
            metro: metro(t),
            stops: read_stops(t, "transit", notes),
        },
        None => StmSection::default(),
    });
    TransitSection { app, stm }
}

/// "mon-fri 06:30-09:30", "sat,sun 10:00-14:00" or "07:00-19:00" (every day).
pub fn parse_window(text: &str) -> Result<Window, String> {
    let shape = || format!("transit hours {text:?}: expected something like 'mon-fri 06:30-09:30'");
    let lower = text.to_lowercase();
    let t = lower.trim();
    let first_blank = t.find(char::is_whitespace);
    let (days_text, times) = match first_blank {
        Some(i)
            if i > 0
                && t[..i]
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == ',' || c == '-') =>
        {
            (&t[..i], t[i..].trim_start())
        }
        _ => ("mon-sun", t),
    };
    // H:MM-H:MM, spaces allowed around the dash
    fn clock(s: &str) -> Option<(u32, &str)> {
        let digits = |s: &str, max: usize| -> Option<(u32, usize)> {
            let n = s.bytes().take(max).take_while(u8::is_ascii_digit).count();
            (n > 0).then(|| (s[..n].parse().unwrap_or(0), n))
        };
        let (h, hn) = digits(s, 2)?;
        let rest = s[hn..].strip_prefix(':')?;
        let (m, mn) = digits(rest, 2)?;
        (mn == 2).then_some((h * 60 + m, &rest[mn..]))
    }
    let (start, rest) = clock(times).ok_or_else(shape)?;
    let rest = rest.trim_start().strip_prefix('-').ok_or_else(shape)?;
    let (end, rest) = clock(rest.trim_start()).ok_or_else(shape)?;
    if !rest.trim().is_empty() {
        return Err(shape());
    }
    let mut days = 0u8;
    for part in days_text.split(',') {
        let (a, b) = part.split_once('-').unwrap_or((part, ""));
        let index = |d: &str| DAYS.iter().position(|x| *x == d);
        let bad = || format!("transit hours {text:?}: days are mon, tue, wed, thu, fri, sat, sun");
        let i = index(a).ok_or_else(bad)?;
        let j = if b.is_empty() {
            i
        } else {
            index(b).ok_or_else(bad)?
        };
        let span: Vec<usize> = if i <= j {
            (i..=j).collect()
        } else {
            (i..7).chain(0..=j).collect()
        };
        for d in span {
            days |= 1 << d;
        }
    }
    if start >= end || end > 24 * 60 {
        return Err(format!(
            "transit hours {text:?}: the end must be after the start, on the same day"
        ));
    }
    Ok(Window { days, start, end })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_text(text: &str) -> (TransitSection, Vec<String>) {
        let mut notes = Vec::new();
        let s = read(&text.parse().unwrap(), &mut notes);
        (s, notes)
    }

    fn commute() -> Vec<Window> {
        vec![
            parse_window("mon-fri 06:30-09:30").unwrap(),
            parse_window("mon-fri 15:30-18:30").unwrap(),
        ]
    }

    #[test]
    fn window_forms() {
        let w = parse_window("mon-fri 06:30-09:30").unwrap();
        assert_eq!((w.days, w.start, w.end), (0b0011111, 390, 570));
        assert!(w.on(0) && w.on(4) && !w.on(5));
        assert_eq!(parse_window("07:00-19:00").unwrap().days, 0b1111111);
        assert_eq!(parse_window("sat,sun 10:00-14:00").unwrap().days, 0b1100000);
        assert_eq!(parse_window("fri-mon 08:00-09:00").unwrap().days, 0b1110001);
        assert_eq!(parse_window("00:00-24:00").unwrap().end, 1440);
        // spaces around the dash, capitals, one-digit hours
        assert_eq!(parse_window(" MON  7:00 - 9:30 ").unwrap().start, 420);
    }

    #[test]
    fn bad_windows_are_refused_with_the_text() {
        for bad in [
            "",
            "mon-fri",
            "funday 06:00-07:00",
            "09:00-08:00",
            "mon 25:00-26:00",
            "mon-fri-sun 06:00-07:00",
            "mon, 06:00-07:00",
            "06:00-07:00 extra",
            "6:0-7:00",
        ] {
            let e = parse_window(bad).unwrap_err();
            assert!(e.contains("transit hours"), "{bad:?}: {e}");
        }
    }

    #[test]
    fn the_transit_app_section_is_read_the_way_python_reads_it() {
        let (s, notes) = read_text(
            r#"
[transit_app]
hours = ["mon-fri 06:30-09:30", "mon-fri 15:30-18:30"]
monthly_calls = 1500

[[transit_app.stops]]
stop = "STM:52552"
route = "24"
label = "Sherbrooke O"
"#,
        );
        assert!(notes.is_empty(), "{notes:?}");
        let app = s.app.unwrap();
        assert_eq!(app.windows, commute());
        assert_eq!(app.hours, ["mon-fri 06:30-09:30", "mon-fri 15:30-18:30"]);
        assert_eq!(app.stops, [AppStop::new("STM:52552", "24", "Sherbrooke O")]);
        assert_eq!(
            (
                app.monthly_calls,
                app.reserve,
                app.min_interval_s,
                app.metro
            ),
            (1500, 50, 180.0, true)
        );
        assert!(s.stm.is_none());
    }

    #[test]
    fn hours_may_be_one_string_and_numbers_are_clamped_or_noted() {
        let (s, notes) = read_text(
            "[transit_app]\nhours = \"07:00-19:00\"\nmonthly_calls = 0\nreserve = -4\nmin_interval_s = \"20\"\nmetro = false\n",
        );
        assert!(notes.is_empty(), "{notes:?}");
        let app = s.app.unwrap();
        assert_eq!(app.windows.len(), 1);
        assert_eq!(
            (
                app.monthly_calls,
                app.reserve,
                app.min_interval_s,
                app.metro
            ),
            (1, 0, 60.0, false)
        );
        let (s, notes) = read_text("[transit_app]\nmonthly_calls = \"lots\"\nreserve = []\n");
        assert_eq!(
            (
                s.app.as_ref().unwrap().monthly_calls,
                s.app.unwrap().reserve
            ),
            (1500, 50)
        );
        assert_eq!(notes.len(), 2, "{notes:?}");
    }

    #[test]
    fn bad_hours_turn_the_transit_app_off_with_a_note_not_into_all_day() {
        for text in [
            "[transit_app]\nhours = [\"weekdays 7-9\"]\n",
            "[transit_app]\nhours = [7.5, {}]\n",
            "transit_app = 3\n",
        ] {
            let (s, notes) = read_text(text);
            assert!(s.app.is_none(), "{text}");
            assert!(
                notes[0].ends_with("the Transit app source is off"),
                "{notes:?}"
            );
        }
        // ... and a [transit] beside it is still read
        let (s, _) = read_text("[transit_app]\nhours = [\"x\"]\n[transit]\nmetro = false\n");
        assert!(!s.stm.unwrap().metro);
    }

    #[test]
    fn a_stop_without_a_stop_is_left_out_with_a_note() {
        let (s, notes) = read_text(
            "[transit_app]\n[[transit_app.stops]]\nstop = \"STM:1\"\n[[transit_app.stops]]\nroute = \"2\"\n",
        );
        assert_eq!(s.app.unwrap().stops.len(), 1);
        assert!(notes.len() == 1 && notes[0].contains("stop 2"), "{notes:?}");
    }

    #[test]
    fn the_stm_section_is_read_the_way_python_reads_it() {
        let (s, notes) = read_text("[transit]\n[[transit.stops]]\nstop = 52552\nroute = 24\n");
        assert!(notes.is_empty());
        let stm = s.stm.unwrap();
        assert!(stm.metro);
        assert_eq!(stm.stops, [AppStop::new("52552", "24", "")]);
        assert_eq!(read_text("").0, TransitSection::default());
        assert_eq!(
            read_text("transit = 1\n").0.stm,
            Some(StmSection::default())
        );
    }

    #[test]
    fn the_source_is_the_app_when_set_up_else_stm_when_it_has_something_to_show() {
        use TransitSource::*;
        const APP: &str = "[transit_app]\n[[transit_app.stops]]\nstop = \"STM:1\"\n";
        const STM: &str = "[transit]\nmetro = true\n";
        let both = format!("{APP}{STM}");
        let src = |text: &str, t: bool, s: bool| read_text(text).0.source(t, s);
        assert_eq!(src(APP, true, true), App);
        assert_eq!(src(APP, false, true), None, "stops alone are not enough");
        assert_eq!(src("[transit_app]\n", true, true), None, "no stops");
        assert_eq!(src(&both, true, true), App, "the app wins");
        assert_eq!(src(&both, false, true), Stm);
        assert_eq!(src(&both, false, false), None);
        assert_eq!(src(STM, false, true), Stm);
        assert_eq!(
            src("[transit]\nmetro = false\n", false, true),
            None,
            "nothing to show"
        );
        assert_eq!(src("", true, true), None);
        assert_eq!(App.label(), "Transit app");
    }
}
