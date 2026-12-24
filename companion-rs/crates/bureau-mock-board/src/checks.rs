//! What is wrong with a message's payload, per PROTOCOL.md: one check per message type the
//! companion sends once signed in (`CHECKS`). An empty list means nothing is wrong.
//!
//! Written from PROTOCOL.md (and checked against the firmware's parsers by the example messages
//! in `protocol/fixtures/`), walking `serde_json::Value` by hand. It must never use the
//! companion's own protocol types: the point is a second, independent reading of the contract.
//! The Python board (deleted in M4 step 7) was the reference until then; a parity test held the
//! two to the same verdicts over a corpus (recorded in docs/ENGINEERING_STATUS.md).
//!
//! Deliberate differences from the Python checks (Rust follows PROTOCOL.md; none was reachable by
//! the parity corpus, and `tests/checks.rs::text_shapes_are_exact` pins the first three):
//! - Python's `$` in `ACCENT` and `SESSION_ID` (used with `.match`) also matches before a trailing
//!   newline, so `"#1EBF57\n"` and `"3f2a91c0\n"` pass there. Here they are wrong.
//! - Python's `\d` in the countdown date matches any Unicode digit. Here only ASCII 0-9.
//! - Python integers have no size limit. serde_json reads an integer beyond `u64` as a float, so
//!   every whole-number check rejects it (the ranges that matter are far below that).
//! - What is not valid JSON for serde never reaches a check: `NaN`, `Infinity`, `1e400` and
//!   lone surrogate escapes (`"\ud800"`) are accepted by Python's `json.loads`, but here the
//!   message fails to decode and is reported as "not a valid JSON message".

use serde_json::{Map, Value};

pub type Data = Map<String, Value>;
pub type Problems = Vec<String>;

/// Longest id the board keeps and can send back in `action` (PROTOCOL.md, `config`).
pub const ID_MAX_BYTES: usize = 23;

/// A message type's check: what is wrong with a payload.
pub type Check = fn(&Data) -> Problems;

/// One row per message type.
pub const CHECKS: &[(&str, Check)] = &[
    ("stats", check_stats),
    ("media", check_media),
    ("lyrics", check_lyrics),
    ("config", check_config),
    ("transit", check_transit),
    ("github", check_github),
    ("lights", check_lights),
    ("countdowns", check_countdowns),
    ("uptime", check_uptime),
    ("claude", check_claude),
    ("mic", check_mic),
    ("display", check_display),
    ("internet", check_internet),
    ("action_result", check_action_result),
];

/// One row per message type the board sends (PROTOCOL.md "Board → companion"): what the mock
/// board sends must pass these, and so must `protocol/fixtures/board/<type>/`, which the firmware's
/// host tests build with the board's own code.
pub const BOARD_CHECKS: &[(&str, Check)] = &[
    ("welcome", check_welcome),
    ("paired", check_paired),
    ("error", check_error),
    ("action", check_action),
    ("diag", check_diag),
    ("screen", check_screen),
    ("forgot", check_forgot),
];

/// The check for a message the board sends.
pub fn board_check_for(kind: &str) -> Option<Check> {
    BOARD_CHECKS
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, f)| *f)
}

/// The check for `kind`, if there is one (an unknown type is ignored, as the board ignores it).
pub fn check_for(kind: &str) -> Option<Check> {
    CHECKS.iter().find(|(k, _)| *k == kind).map(|(_, f)| *f)
}

/// Whether the companion may send this id (PROTOCOL.md `lights`): at most 23 bytes of UTF-8 and
/// no control character, C0, DEL or C1 (U+0080 to U+009F).
pub fn board_can_send_id(s: &str) -> bool {
    s.len() <= ID_MAX_BYTES
        && !s
            .chars()
            .any(|c| (c as u32) < 0x20 || (0x7F..=0x9F).contains(&(c as u32)))
}

// ---- small readers over JSON values -------------------------------------------------------------

/// Python-style `repr` of a JSON value for messages (`None` for absent).
pub fn repr(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "None".into(),
        Some(Value::Bool(true)) => "True".into(),
        Some(Value::Bool(false)) => "False".into(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => {
            let quote = if s.contains('\'') && !s.contains('"') {
                '"'
            } else {
                '\''
            };
            let mut out = String::from(quote);
            for c in s.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if c == quote => {
                        out.push('\\');
                        out.push(c);
                    }
                    c if (c as u32) < 0x20 || c as u32 == 0x7F => {
                        out.push_str(&format!("\\x{:02x}", c as u32));
                    }
                    c => out.push(c),
                }
            }
            out.push(quote);
            out
        }
        Some(Value::Array(a)) => {
            let items: Vec<String> = a.iter().map(|x| repr(Some(x))).collect();
            format!("[{}]", items.join(", "))
        }
        Some(Value::Object(o)) => {
            let items: Vec<String> = o
                .iter()
                .map(|(k, x)| {
                    format!(
                        "{}: {}",
                        repr(Some(&Value::String(k.clone()))),
                        repr(Some(x))
                    )
                })
                .collect();
            format!("{{{}}}", items.join(", "))
        }
    }
}

/// A JSON integer (not a float like `1.0`, not a bool).
fn int(v: Option<&Value>) -> Option<i128> {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .map(i128::from)
            .or_else(|| n.as_u64().map(i128::from)),
        _ => None,
    }
}

fn float(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64(),
        _ => None,
    }
}

fn is_bool(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(_)))
}

fn is_true(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true)))
}

fn string(v: Option<&Value>) -> Option<&str> {
    match v {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

/// What a person would call "set": not null, false, 0, "", [] or {}.
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// A number (int or float, never a bool) of at least `low` and at most `high`.
fn count(v: Option<&Value>, low: f64, high: Option<f64>) -> bool {
    float(v).is_some_and(|f| f >= low && high.is_none_or(|h| f <= h))
}

/// A finite JSON number.
fn number(v: Option<&Value>) -> bool {
    float(v).is_some_and(f64::is_finite)
}

/// A whole number (no fraction, not a bool) within the optional bounds.
fn whole(v: Option<&Value>, low: Option<i128>, high: Option<i128>) -> bool {
    int(v).is_some_and(|n| low.is_none_or(|l| n >= l) && high.is_none_or(|h| n <= h))
}

/// A string of at most `max` UTF-8 bytes.
fn text(v: Option<&Value>, max: usize) -> bool {
    string(v).is_some_and(|s| s.len() <= max)
}

fn has_all(s: &str, ok: impl Fn(char) -> bool, min: usize, max: usize) -> bool {
    let n = s.chars().count();
    (min..=max).contains(&n) && s.chars().all(ok)
}

fn id_chars(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn is_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// A list under `key`, or `default` (empty) when the key is absent. `None` is a present value
/// that is not a list (null included).
fn list_or_empty<'a>(data: &'a Data, key: &str) -> Option<&'a [Value]> {
    match data.get(key) {
        None => Some(&[]),
        Some(Value::Array(a)) => Some(a),
        Some(_) => None,
    }
}

// ---- media, lyrics ------------------------------------------------------------------------------

pub fn check_media(data: &Data) -> Problems {
    let mut p = vec![];
    if !is_bool(data.get("playing")) {
        p.push("'playing' must be true or false".into());
    }
    for flag in ["can_seek", "can_volume"] {
        if data.contains_key(flag) && !is_bool(data.get(flag)) {
            p.push(format!("'{flag}' must be true or false"));
        }
    }
    if is_true(data.get("can_seek"))
        && !(truthy(data.get("title")) && count(data.get("duration_s"), 1.0, None))
    {
        p.push("'can_seek' needs a track with a known 'duration_s'".into());
    }
    for key in ["title", "artist"] {
        if data.contains_key(key) && !text(data.get(key), 95) {
            p.push(format!("'{key}' must be a string of at most 95 bytes"));
        }
    }
    if data.contains_key("shuffle") && !is_bool(data.get("shuffle")) {
        p.push("'shuffle' must be true or false".into());
    }
    if data.contains_key("repeat") && !in_set(data.get("repeat"), &["off", "all", "one"]) {
        p.push("'repeat' must be \"off\", \"all\" or \"one\"".into());
    }
    if data.contains_key("volume") && !whole(data.get("volume"), Some(0), Some(100)) {
        p.push(format!(
            "'volume' must be an integer 0-100, got {}",
            repr(data.get("volume"))
        ));
    }
    if is_true(data.get("can_volume")) && !data.contains_key("volume") {
        p.push("'can_volume' sent without 'volume'".into());
    }
    if let Some(accent) = data.get("accent") {
        match accent {
            Value::String(s) if is_color(s) => {
                if !truthy(data.get("title")) {
                    p.push("'accent' sent without a track".into());
                }
            }
            _ => p.push(format!(
                "'accent' must be \"#RRGGBB\", got {}",
                repr(Some(accent))
            )),
        }
    }
    p
}

/// `lyrics`: `line` (the line being sung, may be "") and `next` are strings short enough for the
/// board's two-line display.
pub fn check_lyrics(data: &Data) -> Problems {
    let mut p = vec![];
    if !data.contains_key("line") {
        p.push("'line' is missing (send \"\" for an instrumental gap)".into());
    }
    for key in ["line", "next"] {
        if let Some(v) = data.get(key) {
            match v {
                Value::String(s) if s.len() > 150 => p.push(format!("'{key}' is over 150 bytes")),
                Value::String(_) => {}
                _ => p.push(format!("'{key}' must be a string")),
            }
        }
    }
    p
}

// ---- uptime -------------------------------------------------------------------------------------

const SITE_STATES: [&str; 3] = ["up", "down", "error"];

pub fn check_uptime(data: &Data) -> Problems {
    let Some(Value::Array(sites)) = data.get("sites") else {
        return vec!["'sites' must be a list".into()];
    };
    let mut p = vec![];
    if sites.len() > 6 {
        p.push(format!("at most 6 sites, got {}", sites.len()));
    }
    for (n, site) in sites.iter().enumerate() {
        let at = format!("sites[{n}]");
        let Some(site) = site.as_object().filter(|s| string(s.get("name")).is_some()) else {
            p.push(format!("{at} needs a 'name'"));
            continue;
        };
        if !text(site.get("name"), 31) {
            p.push(format!("{at}.name is over 31 bytes"));
        }
        if !is_bool(site.get("up")) {
            p.push(format!(
                "{at}.up must be true or false (older boards read only that)"
            ));
        }
        match site.get("state") {
            None | Some(Value::Null) => {}
            Some(state) => match string(Some(state)).filter(|s| SITE_STATES.contains(s)) {
                None => p.push(format!("{at}.state unknown: {}", repr(Some(state)))),
                Some(state) => {
                    if site.get("up") != Some(&Value::Bool(state == "up")) {
                        p.push(format!("{at}.up must be true exactly when state is 'up'"));
                    }
                }
            },
        }
    }
    p
}

// ---- lights -------------------------------------------------------------------------------------

const LIGHT_LINKS: [&str; 2] = ["searching", "unreachable"];
const LIGHT_SCENES: usize = 8;
const GROUP_MEMBERS: i128 = 8;
/// The board keeps this many of `all` and ignores the rest.
const ALL_ENTRIES: usize = 16;

pub fn check_lights(data: &Data) -> Problems {
    let Some(Value::Array(lights)) = data.get("lights") else {
        return vec!["'lights' must be a list".into()];
    };
    let mut p = vec![];
    if lights.len() > 6 {
        p.push(format!("at most 6 lights, got {}", lights.len()));
    }
    for (n, light) in lights.iter().enumerate() {
        let at = format!("lights[{n}]");
        let Some(light) = light
            .as_object()
            .filter(|l| string(l.get("id")).is_some_and(|s| !s.is_empty()))
        else {
            p.push(format!("{at} needs an 'id'"));
            continue;
        };
        if !board_can_send_id(string(light.get("id")).unwrap_or_default()) {
            p.push(format!(
                "{at}.id is one the board drops (over {ID_MAX_BYTES} bytes, or control characters)"
            ));
        }
        if light.contains_key("name") && !text(light.get("name"), 31) {
            p.push(format!("{at}.name must be a string of at most 31 bytes"));
        }
        if string(light.get("kind")) == Some("scene") {
            const NOT_FOR_SCENES: [&str; 9] = [
                "on",
                "link",
                "can_on_off",
                "can_color",
                "color",
                "kelvin",
                "scenes",
                "via",
                "group",
            ];
            if NOT_FOR_SCENES.iter().any(|k| light.contains_key(*k)) {
                p.push(format!(
                    "{at} is a scene: no 'on', 'link', 'can_on_off', colour, scenes or group"
                ));
            }
            continue;
        }
        let on = light.get("on").filter(|v| !v.is_null());
        if on.is_some_and(|v| !v.is_boolean()) {
            p.push(format!("{at}.on must be true, false or null"));
        }
        if light.contains_key("brightness") && !whole(light.get("brightness"), Some(0), Some(100)) {
            p.push(format!("{at}.brightness must be an integer 0-100"));
        }
        for flag in ["can_on_off", "can_color"] {
            if light.contains_key(flag) && !is_bool(light.get(flag)) {
                p.push(format!("{at}.{flag} must be true or false"));
            }
        }
        if light.contains_key("via") && string(light.get("via")).is_none() {
            p.push(format!(
                "{at}.via must be a string (\"bluetooth\" is the one boards know)"
            ));
        }
        if light.contains_key("color") && !string(light.get("color")).is_some_and(is_color) {
            p.push(format!("{at}.color must be '#RRGGBB'"));
        }
        if light.contains_key("kelvin") && !whole(light.get("kelvin"), Some(2000), Some(9000)) {
            p.push(format!("{at}.kelvin must be an integer 2000-9000"));
        }
        if light.contains_key("color") && light.contains_key("kelvin") {
            p.push(format!("{at}: a light shows a colour or a white, not both"));
        }
        if let Some(scenes) = light.get("scenes") {
            match scenes {
                Value::Array(list) if list.len() <= LIGHT_SCENES => {
                    for (k, s) in list.iter().enumerate() {
                        let ok = s.as_object().is_some_and(|s| {
                            string(s.get("id")).is_some_and(|i| has_all(i, id_chars, 1, 7))
                                && string(s.get("name"))
                                    .is_some_and(|n| !n.is_empty() && n.len() <= 23)
                        });
                        if !ok {
                            p.push(format!(
                                "{at}.scenes[{k}] needs an 'id' (1-7 of A-Z a-z 0-9 - _) and a 'name' of 1-23 bytes"
                            ));
                        }
                    }
                }
                _ => p.push(format!(
                    "{at}.scenes must be a list of at most {LIGHT_SCENES}"
                )),
            }
        }
        if let Some(link) = light.get("link") {
            if !string(Some(link)).is_some_and(|l| LIGHT_LINKS.contains(&l)) {
                p.push(format!("{at}.link unknown: {}", repr(Some(link))));
            } else if on.is_some() {
                p.push(format!("{at}.link goes with on: null (no state known)"));
            }
        }
        if light.contains_key("group") {
            p.extend(check_group(&at, light));
        }
    }
    p.extend(check_all(data));
    if let Some(Value::Array(entries)) = data.get("all") {
        p.extend(check_lights_against_all(lights, entries));
    }
    p
}

/// `lights` holds the shown entries of `all`, group marks agreeing. (An entry the board would
/// drop is already flagged on its own, so it is not flagged again here.)
fn check_lights_against_all(lights: &[Value], entries: &[Value]) -> Problems {
    let mut p = vec![];
    let mut by_id: Vec<(&str, &Data)> = vec![];
    for e in entries {
        if let Some((id, e)) = e
            .as_object()
            .and_then(|e| string(e.get("id")).map(|id| (id, e)))
        {
            if by_id.iter().any(|(i, _)| *i == id) {
                p.push(format!(
                    "'all' lists {} twice",
                    repr(Some(&Value::from(id)))
                ));
            } else {
                by_id.push((id, e));
            }
        }
    }
    for (n, light) in lights.iter().enumerate() {
        let Some((light, id)) = light
            .as_object()
            .and_then(|l| string(l.get("id")).map(|id| (l, id)))
        else {
            continue;
        };
        let entry = by_id.iter().find(|(i, _)| *i == id).map(|(_, e)| *e);
        match entry {
            Some(e) if e.get("hidden") == Some(&Value::Bool(false)) => {
                if light.contains_key("group") != is_true(e.get("group")) {
                    p.push(format!(
                        "lights[{n}] and 'all' disagree on whether {} is a group",
                        repr(Some(&Value::from(id)))
                    ));
                }
            }
            _ => p.push(format!(
                "lights[{n}] is shown, so 'all' must list it with hidden: false"
            )),
        }
    }
    p
}

fn check_group(at: &str, light: &Data) -> Problems {
    let Some(group) = light.get("group").and_then(Value::as_object) else {
        return vec![format!("{at}.group must be an object")];
    };
    let (count_n, on_n, missing_n) = (
        int(group.get("count")),
        int(group.get("on")),
        int(group.get("missing")),
    );
    let (Some(count_n), Some(on_n), Some(missing_n)) = (count_n, on_n, missing_n) else {
        return vec![format!(
            "{at}.group needs integer 'count', 'on' and 'missing'"
        )];
    };
    let mut p = vec![];
    if !(1..=GROUP_MEMBERS).contains(&count_n) {
        p.push(format!("{at}.group.count must be 1-{GROUP_MEMBERS}"));
    }
    for (key, n) in [("on", on_n), ("missing", missing_n)] {
        if !(0..=count_n).contains(&n) {
            p.push(format!("{at}.group.{key} must be 0 to count"));
        }
    }
    if light.contains_key("scenes") || light.contains_key("via") {
        p.push(format!("{at} is a group: no scenes or via"));
    }
    if string(light.get("kind")) != Some("light") {
        p.push(format!("{at} is a group: its kind is 'light'"));
    }
    if p.is_empty() {
        // What the board's settle rule relies on: on needs count - missing members on, off needs none.
        let on = light.get("on").filter(|v| !v.is_null());
        if on_n + missing_n > count_n {
            p.push(format!("{at}.group: on + missing is more than count"));
        }
        if missing_n == count_n && !(on.is_none() && light.contains_key("link")) {
            p.push(format!(
                "{at}: no member answers, so 'on' is null with a 'link'"
            ));
        }
        if on == Some(&Value::Bool(true)) && on_n == 0 {
            p.push(format!("{at}: on is true but group.on is 0"));
        }
        if on == Some(&Value::Bool(false)) && on_n != 0 {
            p.push(format!("{at}: on is false but group.on is not 0"));
        }
    }
    p
}

/// `all`: every entry, shown or hidden. A companion sends at most 16 (the board would keep the
/// first 16 and ignore the rest, and skip an entry whose id it can't send back), so more than
/// that, or such an id, is the companion's mistake here, as it is for `lights`.
fn check_all(data: &Data) -> Problems {
    let Some(entries) = data.get("all") else {
        return vec![];
    };
    let Value::Array(entries) = entries else {
        return vec!["'all' must be a list".into()];
    };
    let mut p = vec![];
    if entries.len() > ALL_ENTRIES {
        p.push(format!(
            "at most {ALL_ENTRIES} entries in 'all', got {} (the board ignores the rest)",
            entries.len()
        ));
    }
    for (n, e) in entries.iter().enumerate() {
        let at = format!("all[{n}]");
        let Some(e) = e
            .as_object()
            .filter(|e| string(e.get("id")).is_some_and(|s| !s.is_empty()))
        else {
            p.push(format!("{at} needs an 'id'"));
            continue;
        };
        if !board_can_send_id(string(e.get("id")).unwrap_or_default()) {
            p.push(format!(
                "{at}.id is one the board drops (over {ID_MAX_BYTES} bytes, or control characters)"
            ));
        }
        if !text(e.get("name"), 31) {
            p.push(format!("{at}.name must be a string of at most 31 bytes"));
        }
        for key in ["hidden", "group"] {
            if !is_bool(e.get(key)) {
                p.push(format!("{at}.{key} must be true or false"));
            }
        }
    }
    p
}

// ---- action_result ------------------------------------------------------------------------------

const ACTION_KINDS: [&str; 6] = ["shortcut", "light", "media", "agent", "github", "internet"];

pub fn check_action_result(data: &Data) -> Problems {
    let mut p = vec![];
    if !string(data.get("id")).is_some_and(|s| !s.is_empty()) {
        p.push("'id' must be the action id the board sent".into());
    }
    if !string(data.get("kind")).is_some_and(|k| ACTION_KINDS.contains(&k)) {
        p.push(format!(
            "'kind' must be one of ({}), got {}",
            ACTION_KINDS
                .iter()
                .map(|k| format!("'{k}'"))
                .collect::<Vec<_>>()
                .join(", "),
            repr(data.get("kind"))
        ));
    }
    if !is_bool(data.get("ok")) {
        p.push("'ok' must be true or false".into());
    }
    if let Some(err) = data.get("error") {
        if !text(Some(err), 40) {
            p.push("'error' must be a string of at most 40 bytes".into());
        }
        if is_true(data.get("ok")) {
            p.push("'error' only goes with ok: false".into());
        }
    }
    p
}

// ---- claude -------------------------------------------------------------------------------------

/// Most urgent first.
const CLAUDE_STATES: [&str; 5] = ["permission", "question", "input", "working", "done"];

fn is_session_id(s: &str) -> bool {
    s.len() == 8 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn check_tokens(tokens: Option<&Value>) -> Problems {
    let Some(tokens) = tokens.filter(|v| !v.is_null()) else {
        return vec![];
    };
    let Some(tokens) = tokens.as_object() else {
        return vec!["'tokens' must be an object".into()];
    };
    let mut p = vec![];
    let days_ok = matches!(tokens.get("days"), Some(Value::Array(d))
        if d.len() == 7 && d.iter().all(|n| whole(Some(n), Some(0), None)));
    if !days_ok {
        p.push("'tokens.days' must be 7 counts, oldest first, today last".into());
    }
    match tokens.get("models") {
        None => {}
        Some(Value::Array(models)) if models.len() <= 3 => {
            for (n, m) in models.iter().enumerate() {
                let ok = m.as_object().is_some_and(|m| {
                    string(m.get("name")).is_some_and(|s| !s.is_empty() && s.len() <= 15)
                        && whole(m.get("tokens"), Some(0), None)
                });
                if !ok {
                    p.push(format!(
                        "tokens.models[{n}] needs a name of 1-15 bytes and a token count"
                    ));
                }
            }
        }
        Some(_) => p.push("'tokens.models' must be a list of at most 3".into()),
    }
    p
}

pub fn check_claude(data: &Data) -> Problems {
    let mut p = vec![];
    match data.get("usage") {
        None | Some(Value::Null) => {}
        Some(Value::Object(usage)) => {
            for window in ["five_hour", "seven_day", "seven_day_model"] {
                let w = match usage.get(window) {
                    None | Some(Value::Null) => continue,
                    Some(Value::Object(w)) => w,
                    Some(_) => {
                        p.push(format!("'usage.{window}' must be an object"));
                        continue;
                    }
                };
                if w.contains_key("pct") && !count(w.get("pct"), 0.0, Some(100.0)) {
                    p.push(format!(
                        "'usage.{window}.pct' must be 0-100, got {}",
                        repr(w.get("pct"))
                    ));
                }
                if w.contains_key("resets_in_s") && !count(w.get("resets_in_s"), 0.0, None) {
                    p.push(format!(
                        "'usage.{window}.resets_in_s' must be >= 0, got {}",
                        repr(w.get("resets_in_s"))
                    ));
                }
                let lasts_set = w.get("lasts").is_some_and(|v| !v.is_null());
                if w.contains_key("eta_s") && (!count(w.get("eta_s"), 0.0, None) || lasts_set) {
                    p.push(format!(
                        "'usage.{window}.eta_s' must be >= 0 and not go with 'lasts'"
                    ));
                }
                if w.contains_key("lasts") && !is_true(w.get("lasts")) {
                    p.push(format!("'usage.{window}.lasts' is only ever true"));
                }
                if window == "seven_day_model" {
                    if w.contains_key("eta_s") || w.contains_key("lasts") {
                        p.push("'usage.seven_day_model' has no pace forecast".into());
                    }
                    if !string(w.get("label")).is_some_and(|s| !s.is_empty() && s.len() <= 15) {
                        p.push(
                            "'usage.seven_day_model.label' must be a model name of 1-15 bytes"
                                .into(),
                        );
                    }
                }
            }
            if usage.contains_key("age_s") && !count(usage.get("age_s"), 0.0, None) {
                p.push(format!(
                    "'usage.age_s' must be >= 0, got {}",
                    repr(usage.get("age_s"))
                ));
            }
        }
        Some(_) => p.push("'usage' must be an object or null".into()),
    }
    p.extend(check_tokens(data.get("tokens")));
    let sessions = match data.get("sessions") {
        None | Some(Value::Null) => return p,
        Some(Value::Array(s)) => s,
        Some(_) => {
            p.push("'sessions' must be a list".into());
            return p;
        }
    };
    if sessions.len() > 4 {
        p.push(format!("at most 4 sessions, got {}", sessions.len()));
    }
    let mut ranks = vec![];
    for (n, s) in sessions.iter().enumerate() {
        let at = format!("sessions[{n}]");
        let Some(s) = s.as_object() else {
            p.push(format!("{at} must be an object"));
            continue;
        };
        if !string(s.get("id")).is_some_and(is_session_id) {
            p.push(format!(
                "{at}.id must be 8 lower-case hex characters, got {}",
                repr(s.get("id"))
            ));
        }
        if s.contains_key("project") && !text(s.get("project"), 31) {
            p.push(format!("{at}.project must be a string of at most 31 bytes"));
        }
        if s.contains_key("agent")
            && !string(s.get("agent")).is_some_and(|a| !a.is_empty() && a.len() <= 15)
        {
            p.push(format!(
                "{at}.agent must be a non-empty string of at most 15 bytes"
            ));
        }
        let state = string(s.get("state"));
        match state.and_then(|st| CLAUDE_STATES.iter().position(|c| *c == st)) {
            Some(rank) => ranks.push(rank),
            None => p.push(format!("{at}.state unknown: {}", repr(s.get("state")))),
        }
        if s.contains_key("detail")
            && (string(s.get("detail")).is_none() || state != Some("permission"))
        {
            p.push(format!("{at}.detail is only a tool name, for 'permission'"));
        } else if string(s.get("detail")).is_some_and(|d| d.len() > 23) {
            p.push(format!("{at}.detail is over 23 bytes"));
        }
        if s.contains_key("age_s") && !count(s.get("age_s"), 0.0, None) {
            p.push(format!(
                "{at}.age_s must be >= 0, got {}",
                repr(s.get("age_s"))
            ));
        }
        if s.contains_key("can_show") && !is_true(s.get("can_show")) {
            p.push(format!("{at}.can_show is only ever true"));
        }
    }
    if ranks.windows(2).any(|w| w[0] > w[1]) {
        p.push(
            "sessions must be most urgent first (permission, question, input, working, done)"
                .into(),
        );
    }
    p
}

// ---- stats --------------------------------------------------------------------------------------

/// A value of a `stats` section: its name, lowest and highest allowed (`None`: no top).
type StatsField = (&'static str, f64, Option<f64>);

/// `stats`: each section's values and the range a known one must be in.
const STATS_SECTIONS: &[(&str, &[StatsField])] = &[
    (
        "cpu",
        &[("load", 0.0, Some(100.0)), ("temp", -100.0, Some(1000.0))],
    ),
    ("ram", &[("used_mb", 0.0, None), ("total_mb", 0.0, None)]),
    (
        "gpu",
        &[
            ("load", 0.0, Some(100.0)),
            ("temp", -100.0, Some(1000.0)),
            ("vram_used_mb", 0.0, None),
            ("vram_total_mb", 0.0, None),
        ],
    ),
    ("disk", &[("used_gb", 0.0, None), ("total_gb", 0.0, None)]),
    ("net", &[("up_kbps", 0.0, None), ("down_kbps", 0.0, None)]),
];

pub fn check_stats(data: &Data) -> Problems {
    let mut p = vec![];
    for (name, fields) in STATS_SECTIONS {
        let section = match data.get(*name) {
            None | Some(Value::Null) => continue, // not in this computer's capabilities, or unknown
            Some(Value::Object(s)) => s,
            Some(_) => {
                p.push(format!("'{name}' must be an object or null"));
                continue;
            }
        };
        for (key, low, high) in *fields {
            let value = section.get(*key);
            if value.is_none_or(Value::is_null) {
                continue; // unknown: null, never 0
            }
            if !(number(value) && count(value, *low, *high)) {
                p.push(format!(
                    "'{name}.{key}' must be a number in range or null, got {}",
                    repr(value)
                ));
            }
        }
    }
    p
}

// ---- transit ------------------------------------------------------------------------------------

const LINE_STATES: [&str; 3] = ["normal", "alert", "unknown"];

pub fn check_transit(data: &Data) -> Problems {
    let mut p = vec![];
    if data.contains_key("age_s") && !whole(data.get("age_s"), Some(0), Some(BILLION)) {
        p.push("'age_s' must be a whole number of seconds, 0 or more".into());
    }
    match list_or_empty(data, "lines") {
        None => p.push("'lines' must be a list".into()),
        Some(lines) => {
            for (n, line) in lines.iter().enumerate() {
                let at = format!("lines[{n}]");
                let Some(line) = line
                    .as_object()
                    .filter(|l| string(l.get("id")).is_some_and(|s| !s.is_empty()))
                else {
                    p.push(format!("{at} needs an 'id'"));
                    continue;
                };
                if !text(line.get("id"), 3) {
                    p.push(format!("{at}.id is over 3 bytes"));
                }
                if !string(line.get("status")).is_some_and(|s| LINE_STATES.contains(&s)) {
                    p.push(format!("{at}.status unknown: {}", repr(line.get("status"))));
                }
                if line.contains_key("text") && !text(line.get("text"), 255) {
                    p.push(format!("{at}.text must be a string of at most 255 bytes"));
                }
            }
        }
    }
    let Some(deps) = list_or_empty(data, "departures") else {
        p.push("'departures' must be a list".into());
        return p;
    };
    if deps.len() > 6 {
        p.push(format!("at most 6 departures, got {}", deps.len()));
    }
    for (n, dep) in deps.iter().enumerate() {
        let at = format!("departures[{n}]");
        let Some(dep) = dep
            .as_object()
            .filter(|d| string(d.get("route")).is_some_and(|s| !s.is_empty()))
        else {
            p.push(format!("{at} needs a 'route'"));
            continue;
        };
        if !text(dep.get("route"), 7) {
            p.push(format!("{at}.route is over 7 bytes"));
        }
        if dep.contains_key("label") && !text(dep.get("label"), 39) {
            p.push(format!("{at}.label must be a string of at most 39 bytes"));
        }
        let minutes = match dep.get("minutes") {
            None => Some(&[][..]),
            Some(Value::Array(m)) => Some(&m[..]),
            Some(_) => None,
        };
        match minutes {
            Some(m) if m.len() <= 3 && m.iter().all(|v| whole(Some(v), None, None)) => {
                let nums: Vec<i128> = m.iter().filter_map(|v| int(Some(v))).collect();
                if nums.windows(2).any(|w| w[0] > w[1]) {
                    p.push(format!("{at}.minutes must be soonest first"));
                }
            }
            _ => p.push(format!("{at}.minutes must be up to 3 whole minutes")),
        }
    }
    p
}

// ---- github -------------------------------------------------------------------------------------

const CI_STATES: [&str; 4] = ["success", "failure", "running", "unknown"];
const REVIEWS: [&str; 5] = ["approved", "changes", "review", "draft", "none"];
const TRIAGE_KEYS: [&str; 4] = [
    "needs_triage",
    "ready_for_agent",
    "ready_for_human",
    "needs_info",
];
const BILLION: i128 = 1_000_000_000;

fn pr_id_chars(c: char) -> bool {
    id_chars(c) || c == ':'
}

fn in_set(v: Option<&Value>, set: &[&str]) -> bool {
    string(v).is_some_and(|s| set.contains(&s))
}

/// The `repos` and `minutes` of a `github` payload.
fn check_github_repos(data: &Data) -> Problems {
    let mut p = vec![];
    let repos: &[Value] = match data.get("repos") {
        None => &[],
        Some(Value::Array(r)) if r.len() <= 6 => r,
        Some(_) => {
            p.push("'repos' must be a list of at most 6".into());
            &[]
        }
    };
    for (n, r) in repos.iter().enumerate() {
        let at = format!("repos[{n}]");
        let Some(r) = r.as_object() else {
            p.push(format!("{at} must be an object"));
            continue;
        };
        if !string(r.get("id")).is_some_and(|s| has_all(s, id_chars, 1, 7)) {
            p.push(format!("{at}.id must be 1-7 letters, digits, - or _"));
        }
        if !(text(r.get("name"), 31) && truthy(r.get("name"))) {
            p.push(format!("{at}.name must be text of at most 31 bytes"));
        }
        for key in ["prs_need_you", "issues_for_you", "last_commit_age_s"] {
            if r.contains_key(key) && !whole(r.get(key), Some(0), Some(BILLION)) {
                p.push(format!(
                    "{at}.{key} must be a whole number 0 to 10^9, got {}",
                    repr(r.get(key))
                ));
            }
        }
        if r.contains_key("release") && !text(r.get("release"), 15) {
            p.push(format!("{at}.release must be text of at most 15 bytes"));
        }
        match r.get("ci") {
            None | Some(Value::Null) => {}
            Some(Value::Object(ci)) => {
                for key in ["main", "branch"] {
                    if ci.contains_key(key) && !in_set(ci.get(key), &CI_STATES) {
                        p.push(format!("{at}.ci.{key} unknown: {}", repr(ci.get(key))));
                    }
                }
                if ci.contains_key("branch_name") && !text(ci.get("branch_name"), 23) {
                    p.push(format!(
                        "{at}.ci.branch_name must be text of at most 23 bytes"
                    ));
                }
                if ci.contains_key("age_s") && !whole(ci.get("age_s"), Some(0), Some(BILLION)) {
                    p.push(format!("{at}.ci.age_s must be a whole number 0 to 10^9"));
                }
            }
            Some(_) => p.push(format!("{at}.ci must be an object")),
        }
        let prs: &[Value] = match r.get("prs") {
            None => &[],
            Some(Value::Array(prs)) if prs.len() <= 3 => prs,
            Some(_) => {
                p.push(format!("{at}.prs must be a list of at most 3"));
                &[]
            }
        };
        for (k, pr) in prs.iter().enumerate() {
            let at = format!("{at}.prs[{k}]");
            let Some(pr) = pr.as_object() else {
                p.push(format!("{at} must be an object"));
                continue;
            };
            if !string(pr.get("id")).is_some_and(|s| has_all(s, pr_id_chars, 1, 15)) {
                p.push(format!("{at}.id must be 1-15 letters, digits, :, - or _"));
            }
            if pr.contains_key("title") && !text(pr.get("title"), 47) {
                p.push(format!("{at}.title must be text of at most 47 bytes"));
            }
            if pr.contains_key("number") && !whole(pr.get("number"), Some(0), None) {
                p.push(format!("{at}.number must be a whole number >= 0"));
            }
            if pr.contains_key("ci") && !in_set(pr.get("ci"), &CI_STATES) {
                p.push(format!("{at}.ci unknown: {}", repr(pr.get("ci"))));
            }
            if pr.contains_key("review") && !in_set(pr.get("review"), &REVIEWS) {
                p.push(format!("{at}.review unknown: {}", repr(pr.get("review"))));
            }
            if pr.contains_key("age_s") && !whole(pr.get("age_s"), Some(0), Some(BILLION)) {
                p.push(format!("{at}.age_s must be a whole number 0 to 10^9"));
            }
        }
        match r.get("labels") {
            None | Some(Value::Null) => {}
            Some(Value::Object(labels)) => {
                for key in ["open", "assigned"].into_iter().chain(TRIAGE_KEYS) {
                    if labels.contains_key(key) && !whole(labels.get(key), Some(0), Some(BILLION)) {
                        p.push(format!(
                            "{at}.labels.{key} must be a whole number 0 to 10^9"
                        ));
                    }
                }
                if labels.contains_key("triage") && !is_bool(labels.get("triage")) {
                    p.push(format!("{at}.labels.triage must be true or false"));
                }
            }
            Some(_) => p.push(format!("{at}.labels must be an object")),
        }
        match r.get("firmware") {
            None | Some(Value::Null) => {}
            Some(Value::Object(fw))
                if text(fw.get("latest"), 15)
                    && (!fw.contains_key("board") || text(fw.get("board"), 15)) => {}
            Some(_) => p.push(format!(
                "{at}.firmware needs 'latest' (and optionally 'board') of at most 15 bytes"
            )),
        }
    }
    if let Some(minutes) = data.get("minutes").filter(|v| !v.is_null()) {
        match minutes.get("github").and_then(Value::as_object) {
            None => p.push("'minutes' must be an object with 'github'".into()),
            Some(gh) => {
                for key in ["used", "included"] {
                    if gh.contains_key(key) && !whole(gh.get(key), Some(0), Some(BILLION)) {
                        p.push(format!(
                            "minutes.github.{key} must be a whole number 0 to 10^9, got {}",
                            repr(gh.get(key))
                        ));
                    }
                }
            }
        }
    }
    p
}

fn is_week(s: &str) -> bool {
    s.len() <= 7 && s.bytes().all(|b| (b'0'..=b'4').contains(&b))
}

pub fn check_github(data: &Data) -> Problems {
    let mut p = check_github_repos(data);
    if data.contains_key("user") && !text(data.get("user"), 39) {
        p.push("'user' must be a string of at most 39 bytes".into());
    }
    for key in ["total", "streak"] {
        if data.contains_key(key) && !whole(data.get(key), Some(0), None) {
            p.push(format!(
                "'{key}' must be a whole number >= 0, got {}",
                repr(data.get(key))
            ));
        }
    }
    match data.get("weeks") {
        None => {}
        Some(Value::Array(weeks)) if weeks.len() <= 20 => {
            for (n, week) in weeks.iter().enumerate() {
                if !string(Some(week)).is_some_and(is_week) {
                    p.push(format!(
                        "weeks[{n}] must be up to 7 digits 0-4, got {}",
                        repr(Some(week))
                    ));
                }
            }
        }
        Some(_) => p.push("'weeks' must be a list of at most 20".into()),
    }
    match data.get("counts") {
        None | Some(Value::Null) => {}
        Some(Value::Object(counts)) => {
            for key in ["prs", "reviews", "issues"] {
                if counts.get(key).is_some_and(|v| !v.is_null())
                    && !whole(counts.get(key), Some(0), None)
                {
                    p.push(format!(
                        "'counts.{key}' must be a whole number >= 0 or null, got {}",
                        repr(counts.get(key))
                    ));
                }
            }
        }
        Some(_) => p.push("'counts' must be an object".into()),
    }
    let ci = match data.get("ci") {
        None => &[][..],
        Some(Value::Array(ci)) if ci.len() <= 4 => ci,
        Some(_) => {
            p.push("'ci' must be a list of at most 4".into());
            return p;
        }
    };
    for (n, run) in ci.iter().enumerate() {
        match run
            .as_object()
            .filter(|r| string(r.get("repo")).is_some_and(|s| !s.is_empty()))
        {
            None => p.push(format!("ci[{n}] needs a 'repo'")),
            Some(run) if !text(run.get("repo"), 31) => {
                p.push(format!("ci[{n}].repo is over 31 bytes"));
            }
            Some(run) if !in_set(run.get("status"), &CI_STATES) => {
                p.push(format!(
                    "ci[{n}].status unknown: {}",
                    repr(run.get("status"))
                ));
            }
            Some(_) => {}
        }
    }
    p
}

// ---- countdowns ---------------------------------------------------------------------------------

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

pub fn check_countdowns(data: &Data) -> Problems {
    let Some(Value::Array(events)) = data.get("events") else {
        return vec!["'events' must be a list".into()];
    };
    let mut p = vec![];
    if events.len() > 6 {
        p.push(format!("at most 6 events, got {}", events.len()));
    }
    let mut days = vec![];
    for (n, event) in events.iter().enumerate() {
        let at = format!("events[{n}]");
        let Some(event) = event
            .as_object()
            .filter(|e| string(e.get("title")).is_some_and(|s| !s.is_empty()))
        else {
            p.push(format!("{at} needs a 'title'"));
            continue;
        };
        if !text(event.get("title"), 63) {
            p.push(format!("{at}.title is over 63 bytes"));
        }
        // never negative: the board reads -1 as unknown
        match int(event.get("days")).filter(|d| *d >= 0) {
            Some(d) => days.push(d),
            None => p.push(format!(
                "{at}.days must be whole days from today (0 or more), got {}",
                repr(event.get("days"))
            )),
        }
        if !string(event.get("date")).is_some_and(is_date) {
            p.push(format!(
                "{at}.date must be 'YYYY-MM-DD', got {}",
                repr(event.get("date"))
            ));
        }
    }
    if days.windows(2).any(|w| w[0] > w[1]) {
        p.push("events must be soonest first".into());
    }
    p
}

// ---- config -------------------------------------------------------------------------------------

pub fn check_config(data: &Data) -> Problems {
    let Some(shortcuts) = list_or_empty(data, "shortcuts") else {
        return vec!["'shortcuts' must be a list".into()];
    };
    let mut p = vec![];
    for (n, sc) in shortcuts.iter().enumerate() {
        let at = format!("shortcuts[{n}]");
        let id = sc
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let (Some(id), Some(sc)) = (id, sc.as_object()) else {
            p.push(format!("{at} needs an 'id'"));
            continue;
        };
        if !board_can_send_id(id) {
            p.push(format!(
                "{at}.id is one the board can't send back (over {ID_MAX_BYTES} bytes, or control characters)"
            ));
        }
        for key in ["label", "icon"] {
            if sc.contains_key(key) && string(sc.get(key)).is_none() {
                p.push(format!("{at}.{key} must be a string"));
            }
        }
        if string(sc.get("label")).is_some_and(|l| l.len() > 23) {
            p.push(format!("{at}.label is over 23 bytes"));
        }
        if sc.contains_key("shows") && string(sc.get("shows")) != Some("mic") {
            p.push(format!("{at}.shows must be \"mic\""));
        }
    }
    p
}

// ---- mic, display, internet ---------------------------------------------------------------------

pub fn check_mic(data: &Data) -> Problems {
    match data.get("muted") {
        Some(Value::Null | Value::Bool(_)) => vec![],
        _ => vec!["'muted' must be true, false or null".into()],
    }
}

pub fn check_display(data: &Data) -> Problems {
    if is_bool(data.get("on")) {
        vec![]
    } else {
        vec!["'on' must be true or false".into()]
    }
}

pub fn check_internet(data: &Data) -> Problems {
    let mut p = vec![];
    // null is "unknown"; leaving a field out says the same
    let known = |v: Option<&Value>| v.is_some_and(|v| !v.is_null());
    if known(data.get("online")) && !is_bool(data.get("online")) {
        p.push("'online' must be true, false or null".into());
    }
    for key in ["latency_ms", "jitter_ms", "today_mb", "month_mb"] {
        if known(data.get(key)) && !count(data.get(key), 0.0, None) {
            p.push(format!("'{key}' must be a number, 0 or more, or null"));
        }
    }
    if known(data.get("loss_pct")) && !count(data.get("loss_pct"), 0.0, Some(100.0)) {
        p.push("'loss_pct' must be 0-100 or null".into());
    }
    if known(data.get("since_s")) && !whole(data.get("since_s"), Some(0), None) {
        p.push("'since_s' must be whole seconds or null".into());
    }
    match list_or_empty(data, "hist") {
        None => p.push("'hist' must be a list".into()),
        Some(hist) => {
            if hist.len() > 60 {
                p.push("'hist' has more than 60 samples".into());
            }
            if !hist
                .iter()
                .all(|v| v.is_null() || whole(Some(v), Some(0), Some(9999)))
            {
                p.push("'hist' must be milliseconds (0-9999) or null".into());
            }
        }
    }
    let mut object = |key: &str, ok: &dyn Fn(&Data) -> bool, what: &str| {
        if known(data.get(key)) && !data.get(key).and_then(Value::as_object).is_some_and(ok) {
            p.push(format!("'{key}' must be {what} or null"));
        }
    };
    object(
        "last_drop",
        &|d| whole(d.get("ago_s"), Some(0), None) && whole(d.get("for_s"), Some(0), None),
        "{\"ago_s\", \"for_s\"} in whole seconds",
    );
    object(
        "speed",
        &|d| {
            ["down_mbps", "up_mbps", "ping_ms"]
                .iter()
                .all(|k| count(d.get(*k), 0.0, None))
                && whole(d.get("age_s"), Some(0), None)
        },
        "{\"down_mbps\", \"up_mbps\", \"ping_ms\", \"age_s\"}",
    );
    if data.contains_key("test") && !in_set(data.get("test"), &["running", "failed"]) {
        p.push("'test' must be \"running\" or \"failed\"".into());
    }
    p
}

// ---- what the board sends ----------------------------------------------------------------------

/// Fields of `data` not in `known`: a board message carries nothing PROTOCOL.md does not name.
fn unknown_fields(data: &Data, known: &[&str]) -> Problems {
    data.keys()
        .filter(|k| !known.contains(&k.as_str()))
        .map(|k| format!("'{k}' is not a field of this message"))
        .collect()
}

pub fn check_welcome(data: &Data) -> Problems {
    let mut p = unknown_fields(data, &["firmware", "screen", "art_max", "trial"]);
    if !string(data.get("firmware")).is_some_and(|s| !s.is_empty()) {
        p.push("'firmware' must be the board's version".into());
    }
    let screen_ok = data
        .get("screen")
        .and_then(Value::as_object)
        .is_some_and(|s| {
            whole(s.get("w"), Some(1), None)
                && whole(s.get("h"), Some(1), None)
                && s.keys().all(|k| ["w", "h", "on"].contains(&k.as_str()))
                && (!s.contains_key("on") || is_bool(s.get("on")))
        });
    if !screen_ok {
        p.push("'screen' must be {\"w\", \"h\"} in pixels, and \"on\" true or false".into());
    }
    if data.contains_key("art_max") && !whole(data.get("art_max"), Some(1), Some(65535)) {
        p.push("'art_max' must be the largest cover side, in pixels".into());
    }
    if data.contains_key("trial") && !is_bool(data.get("trial")) {
        p.push("'trial' must be true or false".into());
    }
    p
}

/// `forgot` carries nothing (PROTOCOL.md).
pub fn check_forgot(data: &Data) -> Problems {
    unknown_fields(data, &[])
}

pub fn check_screen(data: &Data) -> Problems {
    let mut p = unknown_fields(data, &["on"]);
    if !is_bool(data.get("on")) {
        p.push("'on' must be true or false".into());
    }
    p
}

pub fn check_paired(data: &Data) -> Problems {
    let mut p = unknown_fields(data, &["token", "board"]);
    let hex64 = string(data.get("token")).is_some_and(|t| {
        t.len() == 64 && t.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    });
    if !hex64 {
        p.push("'token' must be 64 lower-case hex digits".into());
    }
    let name_ok = data
        .get("board")
        .and_then(Value::as_object)
        .is_some_and(|b| b.len() == 1 && string(b.get("name")).is_some_and(|n| !n.is_empty()));
    if !name_ok {
        p.push("'board' must be {\"name\": the board's mDNS hostname}".into());
    }
    p
}

/// PROTOCOL.md `error`: every code the board sends.
pub const ERROR_CODES: [&str; 10] = [
    "bad_token",
    "bad_version",
    "hello_required",
    "replaced",
    "busy",
    "bad_code",
    "pair_closed",
    "pair_locked",
    "pair_storage",
    "tls_required",
];

pub fn check_error(data: &Data) -> Problems {
    let mut p = unknown_fields(data, &["code", "by", "message", "firmware", "trial"]);
    let code = string(data.get("code")).unwrap_or_default();
    if !ERROR_CODES.contains(&code) {
        p.push(format!("'code' unknown: {}", repr(data.get("code"))));
    }
    if let Some(by) = data.get("by") {
        if !["replaced", "busy"].contains(&code) {
            p.push("'by' comes only with replaced and busy".into());
        }
        if !string(Some(by)).is_some_and(|s| !s.is_empty() && s.len() <= 31) {
            p.push("'by' must be a computer's name of 1-31 bytes".into());
        }
    }
    if data.contains_key("message") && string(data.get("message")).is_none() {
        p.push("'message' must be a string".into());
    }
    // What `welcome` says of the firmware, with `busy`: for a companion following an update.
    for field in ["firmware", "trial"] {
        if data.contains_key(field) && code != "busy" {
            p.push(format!("'{field}' comes only with busy"));
        }
    }
    if data.contains_key("firmware") && !string(data.get("firmware")).is_some_and(|s| !s.is_empty())
    {
        p.push("'firmware' must be the board's version".into());
    }
    if data.contains_key("trial") && !is_bool(data.get("trial")) {
        p.push("'trial' must be true or false".into());
    }
    p
}

pub fn check_action(data: &Data) -> Problems {
    let mut p = unknown_fields(data, &["kind", "id"]);
    let kind = string(data.get("kind")).unwrap_or_default();
    if !ACTION_KINDS.contains(&kind) {
        p.push(format!("'kind' unknown: {}", repr(data.get("kind"))));
    }
    let id = string(data.get("id")).unwrap_or_default();
    if id.is_empty() || id.chars().any(char::is_control) {
        p.push("'id' must name something, with no control character".into());
    }
    let digits =
        |s: &str, max: usize| (1..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    let ok = match kind {
        "media" => {
            [
                "play_pause",
                "next",
                "prev",
                "shuffle:on",
                "shuffle:off",
                "repeat:off",
                "repeat:all",
                "repeat:one",
            ]
            .contains(&id)
                || id.strip_prefix("seek:").is_some_and(|n| digits(n, 6))
                || id.strip_prefix("volume:").is_some_and(|n| digits(n, 6))
        }
        "agent" => id.strip_prefix("show:").is_some_and(is_session_id),
        "github" => id
            .strip_prefix("pr:")
            .is_some_and(|i| has_all(i, |c| id_chars(c) || c == ':', 1, 15)),
        "light" => id
            .split_once(':')
            .is_some_and(|(light, _)| !light.is_empty() && board_can_send_id(light)),
        "shortcut" => board_can_send_id(id),
        "internet" => id == "speedtest",
        _ => true,
    };
    if !ok {
        p.push(format!(
            "'id' is not a {kind} id PROTOCOL.md names: {}",
            repr(data.get("id"))
        ));
    }
    p
}

/// PROTOCOL.md `diag` `reset_reason`.
const RESET_REASONS: [&str; 16] = [
    "poweron",
    "external",
    "software",
    "panic",
    "int_wdt",
    "task_wdt",
    "wdt",
    "deepsleep",
    "brownout",
    "sdio",
    "usb",
    "jtag",
    "efuse",
    "power_glitch",
    "cpu_lockup",
    "unknown",
];

pub fn check_diag(data: &Data) -> Problems {
    // Every field is optional (missing means unknown); those present are of their kind.
    let mut p = unknown_fields(
        data,
        &[
            "firmware",
            "uptime_s",
            "heap",
            "httpd_stack_free",
            "lv_objects",
            "rssi",
            "reset_reason",
        ],
    );
    if data.contains_key("firmware") && !text(data.get("firmware"), 31) {
        p.push("'firmware' must be a version of at most 31 bytes".into());
    }
    for key in ["uptime_s", "httpd_stack_free", "lv_objects"] {
        if data.contains_key(key) && !whole(data.get(key), Some(0), None) {
            p.push(format!("'{key}' must be a whole number, 0 or more"));
        }
    }
    if data.contains_key("rssi") && !whole(data.get("rssi"), Some(-127), Some(-1)) {
        p.push("'rssi' must be dBm, below 0".into());
    }
    if let Some(reason) = data.get("reset_reason")
        && !string(Some(reason)).is_some_and(|r| RESET_REASONS.contains(&r))
    {
        p.push(format!("'reset_reason' unknown: {}", repr(Some(reason))));
    }
    match data.get("heap") {
        None => {}
        Some(Value::Object(heap)) => {
            const HEAP: [&str; 5] = [
                "internal_free",
                "internal_min_free",
                "internal_largest",
                "psram_free",
                "psram_min_free",
            ];
            for (key, v) in heap {
                if !HEAP.contains(&key.as_str()) {
                    p.push(format!("'heap.{key}' is not a field of diag"));
                } else if !whole(Some(v), Some(0), None) {
                    p.push(format!("'heap.{key}' must be bytes, 0 or more"));
                }
            }
        }
        Some(_) => p.push("'heap' must be an object".into()),
    }
    p
}
