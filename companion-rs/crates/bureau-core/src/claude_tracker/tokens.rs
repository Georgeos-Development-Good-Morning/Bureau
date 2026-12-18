//! Claude Code's token totals for the Agents page: the last 7 days and the top models.
//!
//! Claude Code writes one JSONL transcript per session under `~/.claude/projects/` (and one per
//! subagent in folders below it). Each response carries the API's `usage`. These are read from
//! where the last read stopped, whole lines only, and nothing is kept but token counts per local
//! day and model name, and the ids of the responses already counted: message text, tool output,
//! prompts and paths never leave the line being read.
//!
//! The transcript format is not a documented one: lines and shapes this doesn't know are skipped,
//! and with nothing from the last week there is no `tokens` at all, which hides the totals on the
//! board (never a row of zeros).
//!
//! What counts: input + output + cache-creation tokens. Cache *reads* are left out: Claude Code
//! reads its context again on every turn, which would make the totals many times what was really
//! written or asked.
//!
//! The shape of this follows deskhub's companion/deskhub/claude_usage.py
//! (https://github.com/zacharyinserra/deskhub, MIT, (c) 2026 Zachary Inserra), reduced to counts.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use serde_json::{Value, json};

use crate::board_slots::{AGENT_TOKEN_MODEL, fit_printable};
use crate::claude::{is_link, refuse_link};

/// The transcripts are looked at this often.
pub const READ_EVERY_S: f64 = 30.0;
const DAYS: i32 = 7;
const MAX_MODELS: usize = 3;
/// A longer line is a tool's output, not a response's usage.
const MAX_LINE_BYTES: u64 = 16 << 20;
/// In one response; more is garbage.
const MAX_TOKENS: u64 = 10_000_000_000;
/// Responses remembered, so one written again isn't counted again; and the longest id kept.
const MAX_SEEN: usize = 100_000;
const MAX_ID: usize = 128;
/// Folders below the root, and files looked at, at most.
const MAX_DEPTH: usize = 6;
const MAX_FILES: usize = 20_000;

/// `$CLAUDE_CONFIG_DIR/projects`, else `~/.claude/projects`.
pub fn default_root() -> Option<PathBuf> {
    root_from(
        std::env::var_os("CLAUDE_CONFIG_DIR"),
        crate::paths::home_dir(),
    )
}

fn root_from(config_dir: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    config_dir
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".claude")))
        .map(|d| d.join("projects"))
}

/// `claude-opus-4-5-20251101` -> `Opus 4.5`, `claude-3-5-haiku-20241022` -> `Haiku 3.5`. A name
/// it can't read is cut to what the board keeps, as it is.
pub fn friendly_model(raw: &str) -> String {
    let raw = raw.trim();
    let name = raw.to_ascii_lowercase();
    let name = name
        .strip_prefix("anthropic.")
        .or_else(|| name.strip_prefix("anthropic/"))
        .unwrap_or(&name);
    let name = name.strip_prefix("claude-").unwrap_or(name);
    let name = name.split_once('[').map_or(name, |(n, _)| n); // "[1m]"
    let mut parts: Vec<&str> = name.split('-').collect();
    let digits =
        |s: &str, max: usize| (1..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    if let Some(last) = parts.last()
        && (*last == "latest" || (last.len() == 8 && digits(last, 8)))
    {
        parts.pop(); // the snapshot's date
    }
    let word = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase());
    let (family, version) = match parts[..] {
        [family, ref version @ ..] if word(family) => (family, version),
        [ref version @ .., family] if word(family) => (family, version), // claude-3-5-haiku
        _ => ("", &parts[..]),
    };
    let text = if !family.is_empty() && version.len() <= 2 && version.iter().all(|v| digits(v, 2)) {
        let name = family[..1].to_ascii_uppercase() + &family[1..];
        if version.is_empty() {
            name
        } else {
            format!("{name} {}", version.join("."))
        }
    } else {
        raw.to_string()
    };
    fit_printable(&text, AGENT_TOKEN_MODEL)
        .trim_end()
        .to_string()
}

/// Tokens per local day and model.
type Days = BTreeMap<Date, BTreeMap<String, u64>>;

/// How far a transcript has been read.
#[derive(Debug, Clone, Copy, Default)]
struct Place {
    offset: u64,
    /// In the middle of a line too long to be of use: skip to its end.
    skipping: bool,
}

#[derive(Debug)]
struct Scanner {
    root: PathBuf,
    places: HashMap<PathBuf, Place>,
    /// The responses counted (message id, request id) and their day, oldest first in `order`.
    seen: HashMap<(String, String), Date>,
    order: VecDeque<(String, String)>,
    days: Days,
}

/// The first day of the week that ends with `today`.
fn week_start(today: Date) -> Date {
    today.saturating_sub((DAYS - 1).days())
}

fn day_at(now: f64, zone: &TimeZone) -> Option<Date> {
    let at = Timestamp::from_second(now as i64).ok()?;
    Some(zone.to_datetime(at).date())
}

impl Scanner {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            places: HashMap::new(),
            seen: HashMap::new(),
            order: VecDeque::new(),
            days: Days::new(),
        }
    }

    /// Reads what the transcripts gained since the last scan.
    fn scan(&mut self, now: f64, zone: &TimeZone) {
        let Some(today) = day_at(now, zone) else {
            return;
        };
        let from = week_start(today);
        // A file not written since before the week holds nothing of it (a day to spare).
        let files = transcripts(&self.root, now - f64::from(DAYS + 1) * 86_400.0);
        let mut places = HashMap::new();
        for (path, len) in files {
            let mut place = self.places.remove(&path).unwrap_or_default();
            if len < place.offset {
                place = Place::default(); // written anew
            }
            if len > place.offset {
                place = self.read(&path, place, from, zone);
            }
            places.insert(path, place);
        }
        self.places = places;
        self.days.retain(|day, _| *day >= from);
        self.seen.retain(|_, day| *day >= from);
        let seen = &self.seen;
        self.order.retain(|id| seen.contains_key(id));
    }

    /// Reads a transcript from `place`; returns where it got to. A last line without its newline
    /// is still being written: the next scan reads it.
    fn read(&mut self, path: &Path, mut place: Place, from: Date, zone: &TimeZone) -> Place {
        let Ok(mut file) = fs::File::open(path) else {
            return place;
        };
        if file.seek(SeekFrom::Start(place.offset)).is_err() {
            return place;
        }
        let mut file = BufReader::with_capacity(1 << 16, file);
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = (&mut file)
                .take(MAX_LINE_BYTES)
                .read_until(b'\n', &mut line);
            let Ok(n) = read else { return place };
            let whole = line.last() == Some(&b'\n');
            let too_long = !whole && n as u64 == MAX_LINE_BYTES;
            if whole || too_long || place.skipping {
                if whole && !place.skipping {
                    self.count(&line, from, zone);
                }
                place.offset += n as u64;
                place.skipping = !whole;
            }
            if n == 0 || !(whole || too_long) {
                return place;
            }
        }
    }

    /// One line: counted if it is a response with token usage from this week.
    fn count(&mut self, line: &[u8], from: Date, zone: &TimeZone) {
        const MARK: &[u8] = b"\"usage\"";
        if !line.windows(MARK.len()).any(|w| w == MARK) {
            return;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
        if value.get("type").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        let Some(message) = value.get("message") else {
            return;
        };
        let Some(usage) = message.get("usage").filter(|u| u.is_object()) else {
            return;
        };
        // "<synthetic>" is Claude Code's own words, not a model's.
        let Some(model) = text(message, "model").filter(|m| !m.is_empty() && !m.starts_with('<'))
        else {
            return;
        };
        let Some(day) = value
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|t| t.parse::<Timestamp>().ok())
            .map(|t| zone.to_datetime(t).date())
            .filter(|day| *day >= from)
        else {
            return;
        };
        if let (Some(message), Some(request)) = (text(message, "id"), text(&value, "requestId"))
            && message.len() <= MAX_ID
            && request.len() <= MAX_ID
        {
            let id = (message, request);
            if self.seen.insert(id.clone(), day).is_some() {
                return;
            }
            self.order.push_back(id);
            if self.order.len() > MAX_SEEN
                && let Some(oldest) = self.order.pop_front()
            {
                self.seen.remove(&oldest);
            }
        }
        let tokens = |key: &str| {
            let n = usage.get(key).and_then(Value::as_u64).unwrap_or(0);
            n.min(MAX_TOKENS)
        };
        let total = tokens("input_tokens")
            + tokens("output_tokens")
            + tokens("cache_creation_input_tokens");
        let models = self.days.entry(day).or_default();
        *models.entry(friendly_model(&model)).or_default() += total;
    }
}

/// The `.jsonl` files under `root` written since `cutoff`, with their length. Links are not
/// followed.
fn transcripts(root: &Path, cutoff: f64) -> Vec<(PathBuf, u64)> {
    let mut found = Vec::new();
    if refuse_link(root).is_err() {
        return found;
    }
    let mut folders = vec![(root.to_path_buf(), 0)];
    let mut looked_at = 0;
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            looked_at += 1;
            if looked_at > MAX_FILES {
                return found;
            }
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_link(&meta) {
                continue;
            }
            if meta.is_dir() {
                if depth < MAX_DEPTH {
                    folders.push((path, depth + 1));
                }
                continue;
            }
            let written = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0.0, |d| d.as_secs_f64());
            if meta.is_file() && path.extension().is_some_and(|e| e == "jsonl") && written >= cutoff
            {
                found.push((path, meta.len()));
            }
        }
    }
    found
}

/// The totals, read on a thread of their own: the first read can be hundreds of megabytes.
#[derive(Debug)]
pub struct TokenStats {
    scanner: Arc<Mutex<Scanner>>,
    /// What the last finished scan counted. A scan under way shows nothing: half a total would be
    /// a wrong number.
    days: Arc<Mutex<Days>>,
    busy: Arc<AtomicBool>,
    next: f64,
    /// None: the computer's, asked each time (it can change).
    zone: Option<TimeZone>,
}

/// Says the scan is over, however it ends.
struct Done(Arc<AtomicBool>);
impl Drop for Done {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl TokenStats {
    pub fn new(root: PathBuf) -> Self {
        Self {
            scanner: Arc::new(Mutex::new(Scanner::new(root))),
            days: Arc::default(),
            busy: Arc::default(),
            next: f64::NEG_INFINITY,
            zone: None,
        }
    }

    fn zone(&self) -> TimeZone {
        self.zone.clone().unwrap_or_else(TimeZone::system)
    }

    /// Starts a scan when one is due and none is running. Never waits for it.
    pub fn update(&mut self, now: f64) {
        if now < self.next || self.busy.swap(true, Ordering::Acquire) {
            return;
        }
        self.next = now + READ_EVERY_S;
        let (done, scanner, days) = (
            Done(self.busy.clone()),
            self.scanner.clone(),
            self.days.clone(),
        );
        let zone = self.zone();
        let started = std::thread::Builder::new()
            .name("claude-tokens".into())
            .spawn(move || {
                let _done = done;
                scan(&scanner, &days, now, &zone);
            });
        if let Err(e) = started {
            tracing::debug!("couldn't start the token scan: {:?}", e.kind());
        }
    }

    /// `tokens` of the `claude` message (PROTOCOL.md): 7 day totals, today last, and the top
    /// models. None before the first scan is done, and when the week holds nothing.
    pub fn snapshot(&self, now: f64) -> Option<Value> {
        let today = day_at(now, &self.zone())?;
        let days = self.days.lock().unwrap_or_else(PoisonError::into_inner);
        let mut totals = Vec::new();
        let mut models: BTreeMap<&str, u64> = BTreeMap::new();
        for back in (0..DAYS).rev() {
            let day = days.get(&today.saturating_sub(back.days()));
            totals.push(day.map_or(0, |models| models.values().sum::<u64>()));
            for (name, n) in day.into_iter().flatten() {
                *models.entry(name).or_default() += n;
            }
        }
        if totals.iter().all(|n| *n == 0) {
            return None;
        }
        let mut top: Vec<(&str, u64)> = models.into_iter().filter(|(_, n)| *n > 0).collect();
        top.sort_by_key(|(_, n)| std::cmp::Reverse(*n)); // equal ones stay by name
        let top: Vec<Value> = top
            .into_iter()
            .take(MAX_MODELS)
            .map(|(name, n)| json!({"name": name, "tokens": n}))
            .collect();
        Some(json!({"days": totals, "models": top}))
    }

    #[cfg(test)]
    fn scan_now(&mut self, now: f64) {
        scan(&self.scanner, &self.days, now, &self.zone());
    }

    #[cfg(test)]
    fn in_zone(mut self, zone: TimeZone) -> Self {
        self.zone = Some(zone);
        self
    }
}

fn scan(scanner: &Mutex<Scanner>, days: &Mutex<Days>, now: f64, zone: &TimeZone) {
    let mut scanner = scanner.lock().unwrap_or_else(PoisonError::into_inner);
    scanner.scan(now, zone);
    *days.lock().unwrap_or_else(PoisonError::into_inner) = scanner.days.clone();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::io::Write;

    /// Days are the computer's local days. The tests' computer is five hours behind UTC.
    fn zone() -> TimeZone {
        TimeZone::fixed(jiff::tz::offset(-5))
    }
    /// 2026-01-15, 12:00 there.
    const NOW: f64 = 1_768_496_400.0;
    const DAY: f64 = 86_400.0;

    /// January `day` 2026 at `hour` there, as Claude Code writes it.
    fn at(day: i8, hour: i8) -> String {
        let there = jiff::civil::date(2026, 1, day).at(hour, 0, 0, 0);
        zone().to_timestamp(there).unwrap().to_string()
    }

    /// One response: 35 tokens that count, and cache reads that don't.
    fn reply(id: &str, when: &str) -> Value {
        json!({"type": "assistant", "timestamp": when, "requestId": format!("req_{id}"),
               "message": {"id": format!("msg_{id}"), "model": "claude-opus-4-5-20251101",
                           "content": [{"type": "text", "text": "SECRET-REPLY"}],
                           "usage": {"input_tokens": 10, "output_tokens": 20,
                                     "cache_creation_input_tokens": 5,
                                     "cache_read_input_tokens": 99999}}})
    }
    fn with(mut v: Value, path: &str, x: Value) -> Value {
        *v.pointer_mut(path).unwrap() = x;
        v
    }
    fn lines(all: &[Value]) -> String {
        all.iter().map(|v| format!("{v}\n")).collect()
    }

    struct Rig {
        dir: tempfile::TempDir,
        stats: TokenStats,
    }
    impl Rig {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir_all(dir.path().join("projects/proj-a/subagents")).unwrap();
            let stats = TokenStats::new(dir.path().join("projects")).in_zone(zone());
            Self { dir, stats }
        }
        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join("projects/proj-a").join(name)
        }
        fn append(&self, name: &str, text: &str) {
            let mut f = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.path(name))
                .unwrap();
            f.write_all(text.as_bytes()).unwrap();
        }
        /// The week's days after a scan.
        fn days(&mut self, now: f64) -> Option<Vec<u64>> {
            self.stats.scan_now(now);
            let snap = self.stats.snapshot(now)?;
            let days = snap["days"].as_array().unwrap();
            Some(days.iter().map(|n| n.as_u64().unwrap()).collect())
        }
        fn today(&mut self) -> u64 {
            self.days(NOW).map_or(0, |d| d[6])
        }
    }

    #[test]
    fn model_names_are_short() {
        for (raw, want) in [
            ("claude-opus-4-5-20251101", "Opus 4.5"),
            ("claude-sonnet-4-20250514", "Sonnet 4"),
            ("claude-3-5-haiku-20241022", "Haiku 3.5"),
            ("claude-3-opus-latest", "Opus 3"),
            ("claude-haiku-5-5", "Haiku 5.5"),
            ("claude-opus-4-5[1m]", "Opus 4.5"),
            ("claude-opus-4-5-20251101[1m]", "Opus 4.5"),
            ("anthropic.claude-fable-5-2", "Fable 5.2"),
            ("something-else-entirely-long-name", "something-else-"),
            ("a\u{7}b-\u{202e}c9", "ab-c9"),
        ] {
            assert_eq!(friendly_model(raw), want, "{raw}");
        }
        assert!(friendly_model(&"é".repeat(400)).len() <= 15);
    }

    #[test]
    fn tokens_are_summed_per_local_day_and_model_without_cache_reads() {
        let mut r = Rig::new();
        let sonnet = with(
            with(
                reply("c", &at(15, 11)),
                "/message/model",
                json!("claude-sonnet-4-5"),
            ),
            "/message/usage/input_tokens",
            json!(1),
        );
        // 23:00 there is the next day in UTC.
        r.append(
            "s1.jsonl",
            &lines(&[reply("a", &at(15, 10)), reply("b", &at(14, 23)), sonnet]),
        );
        r.append("subagents/s2.jsonl", &lines(&[reply("d", &at(9, 0))]));
        assert_eq!(r.days(NOW), Some(vec![35, 0, 0, 0, 0, 35, 61]));
        assert_eq!(
            r.stats.snapshot(NOW).unwrap()["models"],
            json!([{"name": "Opus 4.5", "tokens": 105}, {"name": "Sonnet 4.5", "tokens": 26}])
        );
    }

    #[test]
    fn at_most_three_models_the_biggest_first() {
        let mut r = Rig::new();
        for (i, model) in ["claude-a-1", "claude-b-1", "claude-c-1", "claude-d-1"]
            .iter()
            .enumerate()
        {
            let m = with(reply(model, &at(15, 10)), "/message/model", json!(model));
            let m = with(m, "/message/usage/input_tokens", json!(i * 100));
            r.append("s.jsonl", &lines(&[m]));
        }
        r.stats.scan_now(NOW);
        let snap = r.stats.snapshot(NOW).unwrap();
        let names: Vec<&str> = snap["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["D 1", "C 1", "B 1"]);
    }

    /// Claude Code writes a response once per part of it, and again in a resumed session's file.
    #[test]
    fn a_response_written_again_counts_once() {
        let mut r = Rig::new();
        let one = reply("a", &at(15, 10));
        r.append("s1.jsonl", &lines(&[one.clone(), one.clone(), one.clone()]));
        assert_eq!(r.today(), 35);
        r.append("s1.jsonl", &lines(std::slice::from_ref(&one)));
        r.append("s2.jsonl", &lines(&[one]));
        assert_eq!(r.today(), 35);
    }

    #[test]
    fn junk_is_skipped() {
        let mut r = Rig::new();
        let odd = |path: &str, x: Value| with(reply(path, &at(15, 10)), path, x);
        r.append(
            "s1.jsonl",
            "not json \"usage\"\n{\"usage\": 1}\n[\"usage\"]\n\n",
        );
        r.append(
            "s1.jsonl",
            &lines(&[
                odd("/type", json!("user")),
                odd("/message/model", json!("<synthetic>")),
                odd("/message/model", json!(4)),
                odd("/message/usage", json!(5)),
                odd("/message", json!("usage")),
                odd("/timestamp", json!("yesterday-ish")),
                odd("/timestamp", json!(null)),
                // a count that isn't one is nothing; the others of that response still count
                odd("/message/usage/output_tokens", json!(-5)),
                odd("/message/usage/input_tokens", json!("9")),
                odd("/message/usage/cache_creation_input_tokens", json!(true)),
            ]),
        );
        r.append("notes.txt", &lines(&[reply("t", &at(15, 10))]));
        assert_eq!(r.today(), 15 + 25 + 30);
    }

    #[test]
    fn a_scan_reads_only_what_is_new_and_waits_for_a_whole_line() {
        let mut r = Rig::new();
        r.append("s1.jsonl", &lines(&[reply("a", &at(15, 9))]));
        assert_eq!(r.today(), 35);
        let second = lines(&[reply("b", &at(15, 10))]);
        r.append("s1.jsonl", &second[..40]); // still being written
        assert_eq!(r.today(), 35);
        r.append("s1.jsonl", &second[40..]);
        assert_eq!(r.today(), 70);
        // No request id, so nothing would stop it counting twice if it were read twice.
        let mut anonymous = reply("c", &at(15, 11));
        anonymous.as_object_mut().unwrap().remove("requestId");
        r.append("s1.jsonl", &lines(&[anonymous]));
        assert_eq!((r.today(), r.today()), (105, 105));
        // Rewritten shorter: read from its start.
        fs::write(r.path("s1.jsonl"), lines(&[reply("d", &at(15, 11))])).unwrap();
        assert_eq!(r.today(), 140);
    }

    #[test]
    fn an_enormous_line_is_passed_over() {
        let mut r = Rig::new();
        let half = "x".repeat(MAX_LINE_BYTES as usize / 2 + 10);
        r.append("s1.jsonl", "{\"usage\":\"");
        for _ in 0..2 {
            r.append("s1.jsonl", &half);
            assert_eq!(r.today(), 0);
        }
        r.append(
            "s1.jsonl",
            &format!("\"}}\n{}", lines(&[reply("a", &at(15, 10))])),
        );
        assert_eq!(r.today(), 35);
    }

    #[test]
    fn nothing_to_show_is_none_never_zeros() {
        let mut missing = TokenStats::new(PathBuf::from("/no/such/folder")).in_zone(zone());
        missing.scan_now(NOW);
        assert_eq!(missing.snapshot(NOW), None);
        let mut r = Rig::new();
        assert_eq!(r.days(NOW), None, "no transcripts");
        r.append("old.jsonl", &lines(&[reply("a", "2025-06-01T10:00:00Z")]));
        assert_eq!(r.days(NOW), None, "nothing in the last week");
    }

    #[test]
    fn the_week_moves_on_at_midnight_without_a_scan() {
        let mut r = Rig::new();
        r.append(
            "s1.jsonl",
            &lines(&[reply("a", &at(9, 10)), reply("b", &at(8, 10))]),
        );
        assert_eq!(
            r.days(NOW),
            Some(vec![35, 0, 0, 0, 0, 0, 0]),
            "the 9th to the 15th"
        );
        assert_eq!(
            r.stats.snapshot(NOW + DAY),
            None,
            "the 9th has left the week"
        );
    }

    #[test]
    fn only_counts_days_and_model_names_are_kept() {
        let mut r = Rig::new();
        r.append("s1.jsonl", &lines(&[reply("a", &at(15, 10))]));
        assert_eq!(r.today(), 35);
        assert!(!format!("{:?}", r.stats).contains("SECRET"));
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let mut r = Rig::new();
        let elsewhere = tempfile::tempdir().unwrap();
        let file = elsewhere.path().join("x.jsonl");
        fs::write(&file, lines(&[reply("a", &at(15, 10))])).unwrap();
        std::os::unix::fs::symlink(&file, r.path("s1.jsonl")).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), r.path("linked")).unwrap();
        assert_eq!(r.days(NOW), None);
    }

    /// The first read can be hundreds of megabytes: it is done on its own thread, and nothing is
    /// shown before it is whole (half a total would be a wrong number).
    #[test]
    fn update_reads_in_the_background_at_most_every_thirty_seconds() {
        let mut r = Rig::new();
        r.append("s1.jsonl", &lines(&[reply("a", &at(15, 10))]));
        let soon = |stats: &TokenStats, want: u64| {
            for _ in 0..400 {
                let today = stats.snapshot(NOW).map(|s| s["days"][6].as_u64().unwrap());
                if today == Some(want) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("never {want}: {:?}", stats.snapshot(NOW));
        };
        assert_eq!(r.stats.snapshot(NOW), None);
        r.stats.update(NOW);
        soon(&r.stats, 35);
        r.append("s1.jsonl", &lines(&[reply("b", &at(15, 11))]));
        r.stats.update(NOW + READ_EVERY_S - 1.0);
        std::thread::sleep(std::time::Duration::from_millis(100));
        soon(&r.stats, 35);
        r.stats.update(NOW + READ_EVERY_S);
        soon(&r.stats, 70);
    }

    #[test]
    fn the_transcripts_are_where_claude_code_keeps_them() {
        let root = |config: Option<&str>, home: Option<&str>| {
            root_from(config.map(Into::into), home.map(PathBuf::from))
        };
        assert_eq!(
            root(None, Some("/h")),
            Some(Path::new("/h").join(".claude").join("projects"))
        );
        assert_eq!(
            root(Some("/c"), Some("/h")),
            Some(Path::new("/c").join("projects"))
        );
        assert_eq!(
            root(Some(""), Some("/h")),
            Some(Path::new("/h").join(".claude").join("projects"))
        );
        assert_eq!(root(None, None), None);
    }

    #[test]
    fn the_tracker_sends_them_when_known_and_soon_after_they_change() {
        use super::super::{ClaudeConfig, NoFocus, Tracker};
        let r = Rig::new();
        let mut cfg = ClaudeConfig::new(r.dir.path().join("spool"));
        assert_eq!(cfg.transcripts, None);
        cfg.transcripts = Some(r.dir.path().join("projects"));
        let mut t = Tracker::new(cfg, std::sync::Arc::new(NoFocus));
        let now = crate::claude::now_seconds();
        assert!(
            t.update(now).unwrap().get("tokens").is_none(),
            "unknown, not 0"
        );
        let stamp = Timestamp::from_second(now as i64).unwrap().to_string();
        r.append("s1.jsonl", &lines(&[reply("a", &stamp)]));
        let due = now + READ_EVERY_S + 1.0;
        let sent = (0..400).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            t.update(due)
        });
        // not a minute later, when an unchanged message is repeated
        let sent = sent.expect("sent because the totals changed");
        let total: u64 = sent["tokens"]["days"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_u64)
            .sum();
        assert_eq!(total, 35);
        let doctor = t.doctor(due);
        let line = doctor.iter().find(|(k, _)| *k == "token totals").unwrap();
        assert!(line.1.starts_with("on, from "), "{line:?}");
    }

    #[test]
    fn config_turns_them_off() {
        let read = |text: &str| {
            let rest: toml::Table = toml::from_str(text).unwrap();
            super::super::ClaudeConfig::from_config(&rest, Path::new("/cfg")).transcripts
        };
        assert_eq!(
            read("[claude]\nenabled = true\ntoken_stats = false\n"),
            None
        );
        assert_eq!(read("[claude]\nenabled = false\n"), None);
        assert_eq!(
            read("[claude]\nenabled = true\n"),
            default_root(),
            "on by default"
        );
    }
}
