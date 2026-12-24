//! `bureau board-info` and the file behind it: the board sends
//! `diag` every minute while connected; the running companion keeps the last one in
//! `board-diag.json` in its config folder, and `board-info` reads that file, so it works without
//! a second connection to the board. Unknown values show as "—", never 0.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use crate::atomic;
use crate::text::printable;

pub const DIAG_FILE: &str = "board-diag.json";
/// Three missed messages: the companion is probably not connected.
pub const STALE_S: i64 = 180;
/// The same firmware and reset reason are not written again within this long.
const REWRITE_AFTER: Duration = Duration::from_secs(30);
/// The least time between two writes, whatever changed.
const WRITE_GAP: Duration = Duration::from_secs(5);
/// A report is a few hundred bytes; a file bigger than this is not one (and is not read whole).
const MAX_FILE_BYTES: u64 = 16 * 1024;
const DASH: &str = "\u{2014}";

pub fn diag_path(dir: &Path) -> PathBuf {
    dir.join(DIAG_FILE)
}

fn read(path: &Path) -> Option<Map<String, Value>> {
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_FILE_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    match serde_json::from_str::<Value>(&text).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

/// The board's last report (`board-diag.json`), as everyone reads it: the Status page, doctor,
/// `board-info` and `check-update`. Times are Unix seconds. A report older than `STALE_S` is
/// history: it says nothing of the signal now.
#[derive(Debug, Clone, PartialEq)]
pub struct BoardReport {
    diag: Map<String, Value>,
}

impl BoardReport {
    /// The last report saved in the config folder `dir`; None when there is none (or it is not
    /// one).
    pub fn last(dir: &Path) -> Option<Self> {
        read(&diag_path(dir)).map(Self::of)
    }

    /// A report of what a `diag` said, with its `received_at`.
    pub fn of(diag: Map<String, Value>) -> Self {
        Self { diag }
    }

    /// The firmware the board said it runs, cleaned; None when it didn't say.
    pub fn firmware(&self) -> Option<String> {
        self.diag
            .get("firmware")
            .and_then(Value::as_str)
            .map(|f| printable(f, 32))
            .filter(|f| !f.is_empty())
    }

    /// Seconds since it came; None when it doesn't say.
    pub fn age(&self, now: f64) -> Option<u64> {
        number(self.diag.get("received_at"))
            .filter(|r| r.is_finite())
            .map(|r| (now - r).max(0.0) as u64)
    }

    /// Recent enough to say how the board is now (three messages missed at most).
    pub fn is_fresh(&self, now: f64) -> bool {
        self.age(now).is_some_and(|a| a <= STALE_S as u64)
    }

    /// The board's Wi-Fi signal, from a fresh report only.
    pub fn signal_dbm(&self, now: f64) -> Option<i64> {
        int(self.diag.get("rssi")).filter(|_| self.is_fresh(now))
    }

    /// The signal from a report no older than `max_age_s` and not from the future, within the
    /// board's range (`diag::clean_diag`): a guess at the signal before the board says it again.
    pub fn signal_within(&self, now: f64, max_age_s: f64) -> Option<i64> {
        let at = number(self.diag.get("received_at"))?;
        if !(0.0..=max_age_s).contains(&(now - at)) {
            return None;
        }
        crate::diag::rssi(&crate::diag::clean_diag(&self.diag))
    }

    /// How long ago it came, as `board-info` says it ("2 min 5 s"), or "—".
    pub fn ago(&self, now: f64) -> String {
        self.age(now).map_or(DASH.to_string(), |a| {
            format!("{} ago", duration(Some(&Value::from(a))))
        })
    }

    /// Every line `board-info` prints.
    pub fn lines(&self, now: f64) -> Vec<String> {
        describe(&self.diag, self, now)
    }

    /// The lines doctor shows: when it came, the firmware, how long the board has been up.
    pub fn summary(&self, now: f64) -> Vec<String> {
        let all = self.lines(now);
        let pick = |label: &str| all.iter().find(|l| l.starts_with(label)).cloned();
        ["received:", "firmware:", "uptime:"]
            .into_iter()
            .filter_map(pick)
            .collect()
    }
}

fn number(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
}

/// `1,234.5 KiB`, as Python's `f"{n / 1024:,.1f}"` writes it; "—" when it isn't a number.
pub fn kib(v: Option<&Value>) -> String {
    let Some(n) = number(v).filter(|n| n.is_finite()) else {
        return DASH.into();
    };
    let text = format!("{:.1}", n / 1024.0);
    let (whole, frac) = text.split_once('.').unwrap_or((&text, "0"));
    let (sign, digits) = whole.strip_prefix('-').map_or(("", whole), |d| ("-", d));
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    format!("{sign}{grouped}.{frac} KiB")
}

fn duration(v: Option<&Value>) -> String {
    let Some(n) = number(v).filter(|n| *n >= 0.0 && n.is_finite()) else {
        return DASH.into();
    };
    let s = n as u64;
    let (d, h, m) = (s / 86400, s / 3600 % 24, s / 60 % 60);
    if s < 60 {
        format!("{s} s")
    } else if d > 0 {
        format!("{d} d {h} h {m} min")
    } else if h > 0 {
        format!("{h} h {m} min")
    } else {
        format!("{m} min {} s", s % 60)
    }
}

fn int(v: Option<&Value>) -> Option<i64> {
    v.and_then(Value::as_i64)
}

/// Human-readable lines. `now` is Unix seconds.
fn describe(diag: &Map<String, Value>, report: &BoardReport, now: f64) -> Vec<String> {
    let empty = Map::new();
    let heap = diag
        .get("heap")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let mut when = report.ago(now);
    if report.age(now).is_some() && !report.is_fresh(now) {
        when.push_str(" (old: is the companion connected to the board?)");
    }
    let text = |key: &str| {
        diag.get(key)
            .and_then(Value::as_str)
            .map_or(DASH.to_string(), |s| printable(s, 32))
    };
    let with = |label: &str, value: String| format!("{label:<23}{value}");
    vec![
        with("received:", when),
        with("firmware:", text("firmware")),
        with("uptime:", duration(diag.get("uptime_s"))),
        with("last reset:", text("reset_reason")),
        with(
            "Wi-Fi signal:",
            int(diag.get("rssi")).map_or(DASH.to_string(), |r| format!("{r} dBm")),
        ),
        with(
            "internal RAM free:",
            format!(
                "{} (lowest since boot {}, largest block {})",
                kib(heap.get("internal_free")),
                kib(heap.get("internal_min_free")),
                kib(heap.get("internal_largest"))
            ),
        ),
        with(
            "PSRAM free:",
            format!(
                "{} (lowest since boot {})",
                kib(heap.get("psram_free")),
                kib(heap.get("psram_min_free"))
            ),
        ),
        with(
            "web server stack left:",
            int(diag.get("httpd_stack_free")).map_or(DASH.to_string(), |s| format!("{s} B")),
        ),
        with(
            "LVGL objects:",
            int(diag.get("lv_objects")).map_or(DASH.to_string(), |o| o.to_string()),
        ),
    ]
}

pub fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// What `bureau board-info` prints and its exit code: (text, success).
pub fn report(path: &Path, now: f64) -> (String, bool) {
    let Some(diag) = read(path).map(|diag| BoardReport { diag }) else {
        return (
            format!(
                "no board diagnostics yet ({}).\nThe companion writes them while it is connected to a board whose firmware sends `diag` (every minute). Run `bureau` and try again in a minute.",
                path.display()
            ),
            false,
        );
    };
    let mut out = format!("board diagnostics ({}):", path.display());
    for line in diag.lines(now) {
        out.push_str("\n  ");
        out.push_str(&line);
    }
    (out, true)
}

/// What was last written: firmware, reset reason, when.
type Written = (Option<Value>, Option<Value>, Instant);

/// Keeps the board's last `diag` where `board-info` reads it. Called with each cleaned `diag`
/// (`diag::clean_diag`); the same firmware and reset reason are written at most every 30 s, and
/// anything at most every `WRITE_GAP`, one write at a time: each is flushed to the disk, and the
/// board chooses what it sends. A report that came too soon is written when the gap is over,
/// unless a later one takes its place.
pub struct DiagWriter {
    file: Arc<DiagFile>,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
}

struct DiagFile {
    path: PathBuf,
    gap: Duration,
    state: Mutex<DiagState>,
}

#[derive(Default)]
struct DiagState {
    last: Option<Written>,
    /// Waiting for its turn.
    next: Option<Map<String, Value>>,
    /// Somebody is writing, or waiting to: they take `next` when they are done.
    busy: bool,
}

impl DiagWriter {
    pub fn new(dir: &Path) -> Self {
        Self::with_clock(dir, Box::new(unix_now))
    }

    pub fn with_clock(dir: &Path, clock: Box<dyn Fn() -> f64 + Send + Sync>) -> Self {
        Self {
            file: Arc::new(DiagFile {
                path: diag_path(dir),
                gap: WRITE_GAP,
                state: Mutex::default(),
            }),
            clock,
        }
    }

    #[cfg(test)]
    fn with_gap(mut self, gap: Duration) -> Self {
        Arc::get_mut(&mut self.file).unwrap().gap = gap;
        self
    }

    pub fn record(&self, clean: &Map<String, Value>) {
        if clean.is_empty() {
            return;
        }
        let mut diag = clean.clone();
        diag.insert("received_at".into(), Value::from((self.clock)() as i64));
        let wait = {
            let mut state = self.file.state();
            let since = state.last.as_ref().map(|(f, r, at)| {
                let same = (f.as_ref(), r.as_ref()) == identity(&diag);
                (same, at.elapsed())
            });
            if state.next.is_none() && since.is_some_and(|(same, t)| same && t < REWRITE_AFTER) {
                return;
            }
            state.next = Some(diag);
            if state.busy {
                return;
            }
            state.busy = true;
            since.map_or(Duration::ZERO, |(_, t)| self.file.gap.saturating_sub(t))
        };
        self.file.clone().write_after(wait);
    }
}

/// What makes a report news.
fn identity(diag: &Map<String, Value>) -> (Option<&Value>, Option<&Value>) {
    (diag.get("firmware"), diag.get("reset_reason"))
}

impl DiagFile {
    fn state(&self) -> std::sync::MutexGuard<'_, DiagState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Writes what is waiting, at once or after `wait` on a thread of its own (a plain one: the
    /// program's end doesn't wait for it). The caller has set `busy`.
    fn write_after(self: Arc<Self>, wait: Duration) {
        if wait.is_zero() {
            return self.write();
        }
        let file = self.clone();
        let started = std::thread::Builder::new()
            .name("bureau-diag".into())
            .spawn(move || {
                std::thread::sleep(wait);
                file.write();
            });
        if started.is_err() {
            self.state().busy = false; // the next report tries again
        }
    }

    fn write(self: Arc<Self>) {
        let Some(diag) = self.state().next.take() else {
            self.state().busy = false;
            return;
        };
        let (firmware, reset) = identity(&diag);
        let written = (firmware.cloned(), reset.cloned(), Instant::now());
        self.state().last = Some(written);
        let mut text = serde_json::to_string_pretty(&Value::Object(diag)).unwrap_or_default();
        text.push('\n');
        if text.len() as u64 <= MAX_FILE_BYTES
            && let Err(e) = atomic::write(&self.path, text.as_bytes())
        {
            tracing::warn!("couldn't save {DIAG_FILE}: {e}");
        }
        let more = {
            let mut state = self.state();
            state.busy = state.next.is_some();
            state.busy
        };
        if more {
            let gap = self.gap.max(Duration::from_millis(1)); // never on the caller's thread
            self.write_after(gap);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines of a report made of `d`.
    fn describe(d: &Map<String, Value>, now: f64) -> Vec<String> {
        BoardReport { diag: d.clone() }.lines(now)
    }

    fn saved(dir: &Path, text: &str) -> BoardReport {
        std::fs::write(diag_path(dir), text).unwrap();
        BoardReport::last(dir).unwrap()
    }

    #[test]
    fn the_last_report_is_read_from_the_config_folder_and_asked_by_name() {
        let dir = tempfile::tempdir().unwrap();
        assert!(BoardReport::last(dir.path()).is_none());
        let r = saved(
            dir.path(),
            r#"{"firmware":"0.3.17","uptime_s":100,"rssi":-61,"received_at":1000}"#,
        );
        assert_eq!(r.firmware().as_deref(), Some("0.3.17"));
        assert_eq!(r.age(1030.0), Some(30));
        assert_eq!(r.age(900.0), Some(0), "a clock that went back");
        assert!(r.is_fresh(1000.0 + STALE_S as f64));
        assert_eq!(r.signal_dbm(1030.0), Some(-61));
        assert_eq!(r.ago(1030.0), "30 s ago");
        assert_eq!(
            r.summary(1030.0),
            [
                "received:              30 s ago",
                "firmware:              0.3.17",
                "uptime:                1 min 40 s",
            ]
        );
        // stale: history, so no signal; still its firmware
        let later = 1000.0 + STALE_S as f64 + 1.0;
        assert!(!r.is_fresh(later));
        assert_eq!(r.signal_dbm(later), None);
        assert_eq!(r.firmware().as_deref(), Some("0.3.17"));
        // no time, no firmware: unknown, never fresh
        let r = saved(dir.path(), r#"{"rssi":-61,"firmware":""}"#);
        assert_eq!((r.age(0.0), r.is_fresh(0.0)), (None, false));
        assert_eq!((r.firmware(), r.signal_dbm(0.0)), (None, None));
        assert_eq!(r.ago(0.0), DASH);
    }
    use serde_json::json;

    fn sample() -> Map<String, Value> {
        json!({
            "firmware": "0.3.17", "reset_reason": "power-on", "uptime_s": 93784, "rssi": -61,
            "lv_objects": 412, "httpd_stack_free": 1840,
            "heap": {"internal_free": 123456, "internal_min_free": 98765, "internal_largest": 65536,
                     "psram_free": 7340032, "psram_min_free": 7000000},
            "received_at": 1000
        })
        .as_object()
        .unwrap()
        .clone()
    }

    #[test]
    fn the_lines_are_what_the_python_companion_prints() {
        // Recorded from board_info.describe(sample, now=1030).
        assert_eq!(
            describe(&sample(), 1030.0),
            [
                "received:              30 s ago",
                "firmware:              0.3.17",
                "uptime:                1 d 2 h 3 min",
                "last reset:            power-on",
                "Wi-Fi signal:          -61 dBm",
                "internal RAM free:     120.6 KiB (lowest since boot 96.5 KiB, largest block 64.0 KiB)",
                "PSRAM free:            7,168.0 KiB (lowest since boot 6,835.9 KiB)",
                "web server stack left: 1840 B",
                "LVGL objects:          412",
            ]
        );
    }

    #[test]
    fn what_is_unknown_is_a_dash_never_a_zero() {
        let d = json!({"firmware": "x"}).as_object().unwrap().clone();
        let lines = describe(&d, 2000.0);
        assert_eq!(lines[0], format!("received:              {DASH}"));
        assert_eq!(lines[1], "firmware:              x");
        assert_eq!(lines[2], format!("uptime:                {DASH}"));
        assert_eq!(
            lines[5],
            format!(
                "internal RAM free:     {DASH} (lowest since boot {DASH}, largest block {DASH})"
            )
        );
        assert_eq!(lines[8], format!("LVGL objects:          {DASH}"));
        assert!(lines.iter().all(|l| !l.ends_with(" 0")), "{lines:?}");
    }

    #[test]
    fn an_old_report_says_the_companion_may_be_off() {
        let d = json!({"received_at": 1000, "uptime_s": 59, "heap": {"internal_free": 1234567890}})
            .as_object()
            .unwrap()
            .clone();
        let lines = describe(&d, 1500.0);
        assert_eq!(
            lines[0],
            "received:              8 min 20 s ago (old: is the companion connected to the board?)"
        );
        assert_eq!(lines[2], "uptime:                59 s");
        assert!(lines[5].contains("1,205,632.7 KiB"), "{}", lines[5]);
        let fresh = describe(&d, 1000.0 + STALE_S as f64);
        assert!(
            !fresh[0].contains("old"),
            "exactly three minutes is not yet old"
        );
        let future = describe(&d, 900.0);
        assert_eq!(
            future[0], "received:              0 s ago",
            "a clock that went back doesn't print a negative age"
        );
    }

    #[test]
    fn durations_read_like_python_s() {
        for (s, want) in [
            (0, "0 s"),
            (59, "59 s"),
            (60, "1 min 0 s"),
            (3599, "59 min 59 s"),
            (3600, "1 h 0 min"),
            (86399, "23 h 59 min"),
            (86400, "1 d 0 h 0 min"),
            (90061, "1 d 1 h 1 min"),
        ] {
            assert_eq!(duration(Some(&json!(s))), want);
        }
        assert_eq!(duration(Some(&json!(-1))), DASH);
        assert_eq!(duration(Some(&json!("5"))), DASH);
        assert_eq!(duration(None), DASH);
    }

    #[test]
    fn text_from_the_board_is_cleaned_before_it_is_shown() {
        let mut d = sample();
        d.insert("firmware".into(), json!("0.3\u{1b}[31m.17"));
        assert_eq!(describe(&d, 1030.0)[1], "firmware:              0.3[31m.17");
        assert!(!describe(&d, 1030.0)[1].contains('\u{1b}'));
    }

    #[test]
    fn the_report_without_a_file_says_what_to_do() {
        let dir = tempfile::tempdir().unwrap();
        let (text, ok) = report(&diag_path(dir.path()), 0.0);
        assert!(!ok);
        assert!(
            text.starts_with("no board diagnostics yet (")
                && text.contains("Run `bureau` and try again in a minute."),
            "{text}"
        );
    }

    #[test]
    fn a_file_that_is_not_an_object_is_no_report() {
        let dir = tempfile::tempdir().unwrap();
        let path = diag_path(dir.path());
        for body in ["[]", "5", "garbage", ""] {
            std::fs::write(&path, body).unwrap();
            assert!(read(&path).is_none(), "{body:?}");
        }
    }

    #[test]
    fn the_writer_keeps_the_last_report_where_board_info_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let writer = DiagWriter::with_clock(dir.path(), Box::new(|| 1000.9));
        let mut clean = sample();
        clean.remove("received_at");
        writer.record(&clean);
        let saved = read(&diag_path(dir.path())).unwrap();
        assert_eq!(saved.get("received_at"), Some(&json!(1000)));
        assert_eq!(saved.get("firmware"), Some(&json!("0.3.17")));
        let (text, ok) = report(&diag_path(dir.path()), 1030.0);
        assert!(
            ok && text.contains("  received:              30 s ago"),
            "{text}"
        );
        // The Python companion writes indent=2 and a final newline: so does this.
        let raw = std::fs::read_to_string(diag_path(dir.path())).unwrap();
        assert!(
            raw.starts_with("{\n  \"firmware\"") && raw.ends_with("}\n"),
            "{raw}"
        );
    }

    #[test]
    fn the_same_report_is_not_written_again_within_thirty_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let now = std::sync::Arc::new(Mutex::new(1000.0));
        let n = now.clone();
        let writer = DiagWriter::with_clock(dir.path(), Box::new(move || *n.lock().unwrap()))
            .with_gap(Duration::ZERO);
        let mut clean = sample();
        clean.remove("received_at");
        writer.record(&clean);
        *now.lock().unwrap() = 1010.0;
        clean.insert("uptime_s".into(), json!(1));
        writer.record(&clean);
        assert_eq!(
            read(&diag_path(dir.path())).unwrap().get("received_at"),
            Some(&json!(1000)),
            "skipped"
        );
        // A different reset reason is news.
        clean.insert("reset_reason".into(), json!("panic"));
        writer.record(&clean);
        let saved = read(&diag_path(dir.path())).unwrap();
        assert_eq!(
            (saved.get("received_at"), saved.get("reset_reason")),
            (Some(&json!(1010)), Some(&json!("panic")))
        );
    }

    /// A board whose firmware text alternates (a bug, or malice) must not make the computer write
    /// and flush a file for every message.
    #[test]
    fn a_board_that_changes_its_story_every_message_costs_few_writes_and_the_last_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = diag_path(dir.path());
        // A gap far longer than the loop below, so a slow machine can't end it half way; the
        // last report is then waited for, not raced.
        let writer = DiagWriter::new(dir.path()).with_gap(Duration::from_secs(2));
        let mut clean = sample();
        for n in 0..200 {
            clean.insert("firmware".into(), json!(format!("0.3.{n}")));
            writer.record(&clean);
        }
        let last = || read(&path).unwrap().get("firmware").cloned();
        assert_eq!(last(), Some(json!("0.3.0")), "one write, then the gap");
        for _ in 0..500 {
            if last() == Some(json!("0.3.199")) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the last report was not saved: {:?}", last());
    }

    #[test]
    fn a_file_far_bigger_than_any_report_is_no_report() {
        let dir = tempfile::tempdir().unwrap();
        let path = diag_path(dir.path());
        let pad = "x".repeat(MAX_FILE_BYTES as usize);
        std::fs::write(&path, format!("{{\"firmware\": \"{pad}\"}}")).unwrap();
        assert!(read(&path).is_none());
    }

    #[test]
    fn nothing_known_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        DiagWriter::new(dir.path()).record(&Map::new());
        assert!(!diag_path(dir.path()).exists());
    }
}
