//! Plan usage from T3 Code's provider logs, for when no status line draws.
//!
//! T3 Code (a desktop app over the Claude Agent SDK) draws no Claude Code status line, so the
//! status line's `rate_limits` never come while someone works there. It does log every event the
//! SDK sends, `rate_limit_event` included, one line per event, in
//! `~/.t3/userdata/logs/provider/events.<thread>.log`:
//!
//! ```text
//! [2026-12-15T01:48:32.082Z] NTIVE: {..., {"type":"rate_limit_event","rate_limit_info":{...,
//!   "unifiedWindows":{"five_hour":{"utilization":0.01,"resetsAt":1797314400,...},
//!   "seven_day":{"utilization":0.29,...}}}, ..., "written_at":"2026-12-15T01:48:32.082Z"}}
//! ```
//!
//! This is T3's own log, not a documented format: anything that doesn't read exactly as above is
//! ignored, so usage is then unknown (hidden on the board), never wrong. The logs also hold
//! conversations: only the tail of the newest few files is read, only `rate_limit_event` lines are
//! parsed, and only the two windows' numbers are kept.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::claude::{WINDOWS, Window, is_link, number, refuse_link};

/// How much of the end of each log is read.
pub const TAIL_BYTES: u64 = 256 * 1024;
/// How many logs, newest first: the thread in front may not have talked to Claude lately.
const FILES: usize = 4;
/// At most this many directory entries are looked at.
const MAX_SCAN: usize = 4096;
/// A rate-limit line is under a kilobyte; anything much longer is something else.
const MAX_LINE: usize = 16 * 1024;
/// How deep in a line's JSON the event may sit.
const MAX_DEPTH: usize = 8;
/// The tracker looks again this often.
pub const READ_EVERY_S: f64 = 30.0;

/// `~/.t3/userdata/logs/provider` under `home`.
pub fn default_dir(home: &Path) -> PathBuf {
    home.join(".t3")
        .join("userdata")
        .join("logs")
        .join("provider")
}

/// The newest reading in `dir`: (when, the plan's windows in percent). None when there is none.
pub fn latest_usage(dir: &Path) -> Option<(f64, Vec<(String, Window)>)> {
    refuse_link(dir).ok()?;
    let mut logs: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(dir)
        .ok()?
        .take(MAX_SCAN)
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("events.") && name.ends_with(".log")
        })
        .filter_map(|e| {
            let meta = fs::symlink_metadata(e.path()).ok()?;
            (meta.is_file() && !is_link(&meta)).then_some((meta.modified().ok()?, e.path()))
        })
        .collect();
    logs.sort_by_key(|(when, _)| std::cmp::Reverse(*when));
    logs.into_iter()
        .take(FILES)
        .filter_map(|(_, path)| newest_in(&tail(&path)?))
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

/// The last `TAIL_BYTES` of a file, from its first whole line.
fn tail(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if start == 0 {
        return Some(text);
    }
    text.split_once('\n').map(|(_, rest)| rest.to_string())
}

/// The last reading in some log text.
fn newest_in(text: &str) -> Option<(f64, Vec<(String, Window)>)> {
    text.lines()
        .rev()
        .filter(|l| l.len() <= MAX_LINE && l.contains("\"rate_limit_event\""))
        .find_map(parse_line)
}

/// One log line -> (when, windows), if it holds a well-formed `rate_limit_event`.
pub fn parse_line(line: &str) -> Option<(f64, Vec<(String, Window)>)> {
    let json = &line[line.find('{')?..];
    let value: Value = serde_json::from_str(json).ok()?;
    let event = find_event(&value, 0)?;
    let windows = event
        .get("rate_limit_info")?
        .get("unifiedWindows")?
        .as_object()?;
    let plan: Vec<(String, Window)> = WINDOWS
        .iter()
        .filter_map(|name| {
            let w = windows.get(*name)?;
            let used = number(w.get("utilization")?)?;
            let mut resets = number(w.get("resetsAt")?)?;
            if resets > 1e11 {
                resets /= 1000.0; // milliseconds
            }
            Some((
                name.to_string(),
                Window {
                    pct: ((used * 10_000.0).round() / 100.0).clamp(0.0, 100.0), // 0.29 -> 29, not 28.999…
                    resets_at: resets,
                },
            ))
        })
        .collect();
    if plan.is_empty() {
        return None;
    }
    let when = event
        .get("written_at")
        .and_then(Value::as_str)
        .and_then(utc_seconds)
        .or_else(|| {
            let stamp = line.strip_prefix('[')?.split_once(']')?.0;
            utc_seconds(stamp)
        })?;
    Some((when, plan))
}

fn find_event(value: &Value, depth: usize) -> Option<&Value> {
    if depth > MAX_DEPTH {
        return None;
    }
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("rate_limit_event") {
                return Some(value);
            }
            map.values().find_map(|v| find_event(v, depth + 1))
        }
        Value::Array(list) => list.iter().find_map(|v| find_event(v, depth + 1)),
        _ => None,
    }
}

/// `2026-12-15T01:48:32.082Z` -> Unix seconds. Only this form (UTC, `Z`) is read.
pub fn utc_seconds(text: &str) -> Option<f64> {
    let b = text.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' {
        return None;
    }
    if b[16] != b':' || *b.last()? != b'Z' {
        return None;
    }
    let num = |from: usize, to: usize| -> Option<i64> {
        let s = text.get(from..to)?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, s) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let frac = match &text[19..text.len() - 1] {
        "" => 0.0,
        f if f.starts_with('.') && f.len() > 1 && f[1..].bytes().all(|c| c.is_ascii_digit()) => {
            format!("0{f}").parse().ok()?
        }
        _ => return None,
    };
    // Days from 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + h * 3600 + mi * 60 + s) as f64 + frac)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"[2026-12-15T01:48:32.082Z] NTIVE: {"provider":"claudeAgent","kind":"protocol","payload":{"message":{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1797314400,"rateLimitType":"five_hour","unifiedWindows":{"five_hour":{"utilization":0.01,"resetsAt":1797314400,"status":"allowed"},"seven_day":{"utilization":0.29,"resetsAt":1797609600,"status":"allowed"}},"usageScopes":{"others":{"264d05e766ec":{"utilization":0.26,"resets_at":1797609600,"at_limit":false}}}},"uuid":"u","session_id":"s","written_at":"2026-12-15T01:48:30.500Z"}}}"#;

    fn plan(pairs: &[(&str, f64, f64)]) -> Vec<(String, Window)> {
        pairs
            .iter()
            .map(|(k, pct, resets_at)| {
                (
                    k.to_string(),
                    Window {
                        pct: *pct,
                        resets_at: *resets_at,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn utc_seconds_reads_t3s_stamps_and_nothing_else() {
        assert_eq!(utc_seconds("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(utc_seconds("2026-12-15T01:48:32Z"), Some(1_797_299_312.0));
        assert_eq!(utc_seconds("2026-12-15T01:48:32.5Z"), Some(1_797_299_312.5));
        assert_eq!(utc_seconds("2000-02-29T12:00:00Z"), Some(951_825_600.0));
        for bad in [
            "",
            "2026-12-15 01:48:32Z",
            "2026-12-15T01:48:32",
            "2026-12-15T01:48:32+01:00",
            "2026-13-15T01:48:32Z",
            "2026-12-15T24:00:00Z",
            "2026-12-15T01:48:32.Z",
            "2026-12-15T01:48:32.x1Z",
            "２026-12-15T01:48:32Z",
        ] {
            assert_eq!(utc_seconds(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_rate_limit_line_gives_both_windows_in_percent_at_its_written_at() {
        let (when, got) = parse_line(LINE).unwrap();
        assert_eq!(when, 1_797_299_310.5, "written_at, not the line's stamp");
        assert_eq!(
            got,
            plan(&[
                ("five_hour", 1.0, 1_797_314_400.0),
                ("seven_day", 29.0, 1_797_609_600.0)
            ])
        );
    }

    #[test]
    fn odd_lines_give_nothing_and_odd_values_are_clamped_or_dropped() {
        assert!(parse_line("[2026-12-15T01:48:32.082Z] NTIVE: not json").is_none());
        assert!(parse_line(r#"{"type":"assistant","message":"rate_limit_event"}"#).is_none());
        // no unifiedWindows, or no usable window
        assert!(parse_line(r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed"},"written_at":"2026-12-15T01:48:32Z"}"#).is_none());
        assert!(parse_line(r#"{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":"x","resetsAt":1}}},"written_at":"2026-12-15T01:48:32Z"}"#).is_none());
        // no time at all
        assert!(parse_line(r#"{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.5,"resetsAt":1}}}}"#).is_none());
        // the line's stamp stands in for written_at; >100 % is clamped; milliseconds become seconds
        let (when, got) = parse_line(r#"[2026-12-15T01:48:32Z] X: {"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":1.7,"resetsAt":1797314400000}}}}"#).unwrap();
        assert_eq!(when, 1_797_299_312.0);
        assert_eq!(got, plan(&[("five_hour", 100.0, 1_797_314_400.0)]));
    }

    fn write(dir: &Path, name: &str, text: &str) {
        fs::write(dir.join(name), text).unwrap();
    }

    #[test]
    fn the_newest_reading_across_the_logs_wins_and_other_files_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(latest_usage(dir.path()), None, "no logs");
        assert_eq!(latest_usage(&dir.path().join("missing")), None);
        let older = LINE.replace("01:48:30.500Z", "01:00:00Z");
        write(
            dir.path(),
            "events.a.log",
            &format!("noise\n{older}\nmore noise\n"),
        );
        write(
            dir.path(),
            "events.b.log",
            &format!("{LINE}\nlater, no event\n"),
        );
        // a rotated log and a stranger are not read, even with a newer reading
        let newest = LINE.replace("01:48:30.500Z", "09:00:00Z");
        write(dir.path(), "events.b.log.1", &newest);
        write(dir.path(), "other.log", &newest);
        let (when, got) = latest_usage(dir.path()).unwrap();
        assert_eq!(when, 1_797_299_310.5);
        assert_eq!(got[1].1.pct, 29.0);
    }

    fn tracker_on(spool: &Path, logs: &Path) -> super::super::Tracker {
        let mut cfg = super::super::ClaudeConfig::new(spool.to_path_buf());
        cfg.t3_logs = Some(logs.to_path_buf());
        super::super::Tracker::new(cfg, std::sync::Arc::new(super::super::NoFocus))
    }

    // LINE's written_at, and a moment after it
    const AT: f64 = 1_797_299_310.5;

    #[test]
    fn the_tracker_shows_t3s_reading_and_a_newer_status_line_still_wins() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        fs::create_dir(&logs).unwrap();
        let mut t = tracker_on(&dir.path().join("spool"), &logs);
        // nothing yet: usage stays unknown, never 0
        assert!(t.update(AT + 10.0).unwrap().get("usage").is_none());
        write(&logs, "events.a.log", &format!("{LINE}\n"));
        // looked at most every READ_EVERY_S
        assert!(t.update(AT + 20.0).is_none());
        let data = t.update(AT + 10.0 + READ_EVERY_S).unwrap();
        assert_eq!(data["usage"]["five_hour"]["pct"], 1);
        assert_eq!(data["usage"]["seven_day"]["pct"], 29);
        assert_eq!(data["usage"]["age_s"], (10.0 + READ_EVERY_S) as i64);
        // a status line says more, later: the same old T3 line doesn't take it back
        t.apply(&crate::claude::Event {
            ts: AT + 100.0,
            event: crate::claude::STATUS_EVENT.into(),
            rate_limits: Some(plan(&[("five_hour", 7.0, 1_797_314_400.0)])),
            ..Default::default()
        });
        let data = t.update(AT + 200.0).unwrap();
        assert_eq!(data["usage"]["five_hour"]["pct"], 7);
        let doctor = t.doctor(AT + 200.0);
        let line = doctor.iter().find(|(k, _)| *k == "usage from T3 Code");
        assert_eq!(line.unwrap().1, "read 200 s ago");
    }

    #[test]
    fn a_reading_from_the_future_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "events.a.log", LINE);
        let mut t = tracker_on(&dir.path().join("spool"), dir.path());
        assert!(t.update(AT - 3600.0).unwrap().get("usage").is_none());
    }

    #[test]
    fn config_turns_it_off_or_points_it_elsewhere() {
        let read = |text: &str| {
            let rest: toml::Table = toml::from_str(text).unwrap();
            super::super::ClaudeConfig::from_config(&rest, Path::new("/cfg")).t3_logs
        };
        assert_eq!(
            read("[claude]\nenabled = true\nusage_from_t3 = false\n"),
            None
        );
        assert_eq!(
            read("[claude]\nenabled = true\nt3_logs = \"/x/logs\"\n"),
            Some(PathBuf::from("/x/logs"))
        );
        assert_eq!(read("[claude]\nenabled = false\n"), None, "Claude off");
        if let Some(home) = crate::paths::home_dir() {
            assert_eq!(
                read("[claude]\nenabled = true\n"),
                Some(default_dir(&home)),
                "on by default"
            );
        }
    }

    #[test]
    fn only_the_tail_of_a_long_log_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let filler = "x".repeat(1000) + "\n";
        let old = LINE.replace("\"utilization\":0.29", "\"utilization\":0.99");
        let mut text = format!("{old}\n");
        for _ in 0..(TAIL_BYTES as usize / filler.len() + 10) {
            text.push_str(&filler);
        }
        write(dir.path(), "events.a.log", &text);
        assert_eq!(
            latest_usage(dir.path()),
            None,
            "the reading is too far back"
        );
        text.push_str(LINE);
        write(dir.path(), "events.a.log", &text);
        assert_eq!(latest_usage(dir.path()).unwrap().1[1].1.pct, 29.0);
    }
}
