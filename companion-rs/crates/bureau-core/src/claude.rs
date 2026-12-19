//! The Claude Code side of the `claude` integration: what `bureau claude-hook`
//! and `bureau claude-statusline` write, and how the companion reads it back.
//!
//! Each run writes at most one small JSON file into the spool folder (`claude-spool` in the
//! config folder: the same place and format as the Python companion, so hooks of either kind
//! feed either companion). There is no network listener. Only a whitelist of fields is ever
//! written: the event name, the first 8 hex characters of the session id, the last component of
//! the working directory, the notification type, the tool name, the agent's name, the
//! rate-limit numbers and, on Windows, the process ids of the hook's parents, so "Show on PC"
//! can find the session's terminal window. Prompt text, tool arguments, tool output, transcript
//! paths and messages are never written, whatever the caller sends.
//!
//! ```text
//! {"v":1,"ts":1764000000.5,"event":"PermissionRequest","session":"3f2a91c0","project":"bureau","tool":"Bash"}
//! {"v":1,"ts":1764000000.5,"event":"StatusLine","rate_limits":{"five_hour":{"pct":42.0,"resets_at":1764007200.0}}}
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use crate::board_slots::{AGENT_DETAIL, AGENT_NAME, AGENT_PROJECT, AGENT_SESSION_ID};
use crate::text::printable;

pub const SPOOL_VERSION: u64 = 1;
/// The companion ignores bigger files...
pub const MAX_FILE_BYTES: usize = 4096;
/// ...and older ones (seconds): the one age after which an event is no longer read, pruned by the
/// hooks, drained, and left out of `bureau doctor`. What a session that old still shows is the
/// tracker's to say (`claude_tracker::expire`: waiting for you 8 hours, anything else 30 minutes).
pub const MAX_AGE_S: f64 = 8.0 * 3600.0;
/// A hook's stdin can carry a whole tool output; bigger is drained and dropped.
pub const MAX_STDIN_BYTES: usize = 8 << 20;
/// Hooks also clear stale files now and then (the companion may not be running).
pub const PRUNE_ONE_IN: u32 = 50;
pub const MAX_SPOOL_SCAN: usize = 4096;
pub const PIDS_MAX: usize = 12;
pub const DISABLED_MARKER: &str = ".disabled";
pub const STATUS_EVENT: &str = "StatusLine";
pub const SPOOL_DIR: &str = "claude-spool";

pub const HOOK_EVENTS: [&str; 8] = [
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "PermissionRequest",
    "PostToolUse",
    "Notification",
    "Stop",
    "SubagentStop",
];

/// Events that carry the process chain: not `PostToolUse` (after every tool call: it would cost a
/// process snapshot each time), nor the ones that end a session.
const PIDS_EVENTS: [&str; 5] = [
    "SessionStart",
    "UserPromptSubmit",
    "PermissionRequest",
    "Notification",
    "Stop",
];

/// The plan's two windows, in the order they are written.
pub const WINDOWS: [&str; 2] = ["five_hour", "seven_day"];

/// Where Claude Code's hooks drop events for the companion to pick up.
pub fn spool_dir(config_dir: &Path) -> PathBuf {
    config_dir.join(SPOOL_DIR)
}

// ---- field cleaning ---------------------------------------------------------------------

/// Printable text, trimmed, fitted to a slot of `max_bytes` (`board_slots::fit`).
pub fn clip_text(text: &str, max_bytes: usize) -> String {
    let kept = printable(text, usize::MAX);
    let clipped = crate::board_slots::fit(kept.trim(), max_bytes);
    clipped.trim_end().to_string()
}

/// First 8 hex characters of a session id (a UUID), or None.
pub fn session_id8(value: &Value) -> Option<String> {
    let head: String = value
        .as_str()?
        .trim()
        .to_lowercase()
        .chars()
        .take(AGENT_SESSION_ID)
        .collect();
    (head.len() == AGENT_SESSION_ID
        && head
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then_some(head)
}

/// Is `text` exactly what `session_id8` would make of it: 8 lower-case hex characters?
/// (What the board may name in `show:<id>`.)
pub fn is_session_id(text: &str) -> bool {
    text.len() == AGENT_SESSION_ID
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Last path component of a working directory (POSIX or Windows), fitted to its slot.
pub fn project_name(cwd: &Value) -> Option<String> {
    let path = cwd.as_str()?.replace('\\', "/");
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let clipped = clip_text(last, AGENT_PROJECT);
    (!clipped.is_empty()).then_some(clipped)
}

fn token(value: &Value, max_bytes: usize) -> Option<String> {
    let clipped = clip_text(value.as_str()?, max_bytes);
    (!clipped.is_empty()).then_some(clipped)
}

/// A finite JSON number (never a bool).
pub fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|f| f.is_finite())
}

/// The status line's `rate_limits`, reduced to `{window: {pct, resets_at}}`; None if no window.
pub fn rate_limits(raw: &Value) -> Option<Map<String, Value>> {
    let raw = raw.as_object()?;
    let mut out = Map::new();
    for window in WINDOWS {
        let Some(w) = raw.get(window).and_then(Value::as_object) else {
            continue;
        };
        let (Some(pct), Some(mut resets)) = (
            w.get("used_percentage").and_then(number),
            w.get("resets_at").and_then(number),
        ) else {
            continue;
        };
        if resets <= 0.0 {
            continue;
        }
        if resets > 1e11 {
            resets /= 1000.0; // milliseconds, not seconds
        }
        let mut entry = Map::new();
        entry.insert("pct".into(), pct.clamp(0.0, 100.0).into());
        entry.insert("resets_at".into(), resets.into());
        out.insert(window.into(), Value::Object(entry));
    }
    (!out.is_empty()).then_some(out)
}

// ---- the hook's events ------------------------------------------------------------------

/// The hook's parent processes, nearest first, and (Windows) when each was created.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chain {
    pub pids: Vec<u32>,
    /// `Some`: recorded as `pid_times` (an empty list when no parent could be verified).
    pub times: Option<Vec<(u32, u64)>>,
}

/// The creation times to record for `pids` (the parents of `own`): a parent must already have
/// existed when its child was created; a newer process with that id means the original parent
/// exited, and the chain ends there.
pub fn verified_times(
    own: u32,
    pids: &[u32],
    created: impl Fn(u32) -> Option<u64>,
) -> Vec<(u32, u64)> {
    let mut child = created(own);
    let mut times = Vec::new();
    for &pid in pids {
        let now = created(pid);
        match (child, now) {
            (Some(c), Some(n)) if n <= c => {
                times.push((pid, n));
                child = Some(n);
            }
            _ => break,
        }
    }
    times
}

/// A hook's stdin JSON -> the spool event to write (whitelisted fields only), or None.
/// `chain` gives the process ids to record for the events that carry them.
pub fn hook_event(
    obj: &Value,
    now: f64,
    chain: Option<&dyn Fn() -> Chain>,
) -> Option<Map<String, Value>> {
    let obj = obj.as_object()?;
    let name = obj.get("hook_event_name")?.as_str()?;
    let sid = session_id8(obj.get("session_id")?)?;
    if !HOOK_EVENTS.contains(&name) {
        return None;
    }
    let mut ev = Map::new();
    ev.insert("v".into(), SPOOL_VERSION.into());
    ev.insert("ts".into(), now.into());
    ev.insert("event".into(), name.into());
    ev.insert("session".into(), sid.into());
    if let Some(project) = obj.get("cwd").and_then(project_name) {
        ev.insert("project".into(), project.into());
    }
    // Not sent by Claude Code (its sessions are named "Claude" by the companion); other AI
    // tools feeding this hook name themselves ("omp").
    if let Some(agent) = obj.get("agent").and_then(|a| token(a, AGENT_NAME)) {
        ev.insert("agent".into(), agent.into());
    }
    if let Some(chain) = chain
        && PIDS_EVENTS.contains(&name)
    {
        let found = chain();
        if !found.pids.is_empty() {
            ev.insert(
                "pids".into(),
                Value::Array(found.pids.iter().map(|p| (*p).into()).collect()),
            );
            if let Some(times) = found.times {
                let map: Map<String, Value> = times
                    .into_iter()
                    .map(|(pid, t)| (pid.to_string(), t.into()))
                    .collect();
                ev.insert("pid_times".into(), Value::Object(map));
            }
        }
    }
    if name == "PermissionRequest" || name == "PostToolUse" {
        if let Some(tool) = obj.get("tool_name").and_then(|t| token(t, AGENT_DETAIL)) {
            ev.insert("tool".into(), tool.into());
        }
    } else if name == "Notification"
        && let Some(nt) = obj.get("notification_type").and_then(Value::as_str)
        && !nt.is_empty()
        && nt.chars().count() <= 32
        && nt.chars().all(|c| c.is_alphanumeric() || c == '_')
    {
        ev.insert("notification_type".into(), nt.into());
    }
    Some(ev)
}

/// A status line's stdin JSON -> a usage spool event, or None when it has no rate limits.
pub fn status_event(obj: &Value, now: f64) -> Option<Map<String, Value>> {
    let obj = obj.as_object()?;
    let limits = rate_limits(obj.get("rate_limits")?)?;
    let mut ev = Map::new();
    ev.insert("v".into(), SPOOL_VERSION.into());
    ev.insert("ts".into(), now.into());
    ev.insert("event".into(), STATUS_EVENT.into());
    ev.insert("rate_limits".into(), Value::Object(limits));
    if let Some(sid) = obj.get("session_id").and_then(session_id8) {
        ev.insert("session".into(), sid.into());
    }
    if let Some(project) = obj.get("cwd").and_then(project_name) {
        ev.insert("project".into(), project.into());
    }
    Some(ev)
}

/// `Opus 4.5 · 5h 42% · 7d 18%`, with whatever parts are known.
pub fn default_line(obj: &Value) -> String {
    let name = obj.as_object().and_then(|o| match o.get("model")? {
        Value::Object(m) => m
            .get("display_name")
            .and_then(|v| token(v, 40))
            .or_else(|| m.get("id").and_then(|v| token(v, 40))),
        Value::String(_) => token(&o["model"], 40),
        _ => None,
    });
    let mut parts = vec![name.unwrap_or_else(|| "Claude".into())];
    if let Some(limits) = obj.get("rate_limits").and_then(rate_limits) {
        for (window, label) in [("five_hour", "5h"), ("seven_day", "7d")] {
            if let Some(pct) = limits
                .get(window)
                .and_then(|w| w.get("pct"))
                .and_then(Value::as_f64)
            {
                parts.push(format!("{label} {}%", pct.round_ties_even() as i64));
            }
        }
    }
    parts.join(" \u{b7} ")
}

// ---- the spool --------------------------------------------------------------------------

/// Also catches Windows junctions and other reparse points.
pub fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_type().is_symlink() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// An error if `path` is a link (nothing if it doesn't exist).
pub fn refuse_link(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if is_link(&m) => Err(io::Error::other("refusing a linked path")),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn unix_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

pub fn now_seconds() -> f64 {
    unix_seconds()
}

fn random_bytes<const N: usize>() -> [u8; N] {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut out = [0u8; N];
    if SystemRandom::new().fill(&mut out).is_err() {
        // never in practice; the name only has to differ from another hook's
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        for (i, b) in out.iter_mut().enumerate() {
            *b = (n >> ((i % 4) * 8)) as u8;
        }
    }
    out
}

/// A spool file's name (or the temporary one, with its dot and `.tmp`).
pub fn is_spool_file(name: &str) -> bool {
    let name = name
        .strip_prefix('.')
        .and_then(|n| n.strip_suffix(".tmp"))
        .unwrap_or(name);
    let Some(stem) = name.strip_suffix(".json") else {
        return false;
    };
    let Some((time, rand)) = stem.split_once('-') else {
        return false;
    };
    time.len() == 20
        && time.bytes().all(|b| b.is_ascii_digit())
        && rand.len() == 8
        && rand
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Atomically drops one event file into the spool. Does nothing if the spool folder doesn't
/// exist or carries a disabled marker (`claude-setup --remove`), or the event is too big.
pub fn write_event(event: &Map<String, Value>, spool: &Path) -> io::Result<Option<PathBuf>> {
    refuse_link(spool)?;
    if !spool.is_dir() {
        return Ok(None);
    }
    let marker = spool.join(DISABLED_MARKER);
    refuse_link(&marker)?;
    if marker.exists() {
        return Ok(None);
    }
    let data = serde_json::to_vec(event).map_err(io::Error::other)?;
    if data.len() > MAX_FILE_BYTES {
        return Ok(None);
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let rand: String = random_bytes::<4>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let name = format!("{nanos:020}-{rand}.json");
    let tmp = spool.join(format!(".{name}.tmp"));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    if let Err(e) = file.write_all(&data) {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    drop(file);
    let last = spool.join(&name);
    if let Err(e) = fs::rename(&tmp, &last) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if u32::from_le_bytes(random_bytes::<4>()).is_multiple_of(PRUNE_ONE_IN) {
        prune(spool, unix_seconds(), MAX_AGE_S, false);
    }
    Ok(Some(last))
}

/// Deletes spool files (and stray temporary files) older than `max_age`. Returns how many.
pub fn prune(spool: &Path, now: f64, max_age: f64, temp_only: bool) -> usize {
    let mut removed = 0;
    if refuse_link(spool).is_err() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(spool) else {
        return 0;
    };
    for entry in entries.take(MAX_SPOOL_SCAN).flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let temp = name.ends_with(".json.tmp");
        if !(temp || (name.ends_with(".json") && !temp_only)) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        let Some(modified) = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        else {
            continue;
        };
        if meta.is_file() && !is_link(&meta) && now - modified.as_secs_f64() > max_age {
            removed += usize::from(fs::remove_file(entry.path()).is_ok());
        }
    }
    removed
}

/// All of `input` (so Claude Code never sees a broken pipe), or None if over `limit`.
pub fn read_stdin(mut input: impl Read, limit: usize) -> Option<Vec<u8>> {
    let mut kept = Vec::new();
    let mut size = 0usize;
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = match input.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        size = size.saturating_add(n);
        if size <= limit {
            kept.extend_from_slice(&buf[..n]);
        }
    }
    (size <= limit).then_some(kept)
}

/// Lenient JSON from a hook's stdin: invalid UTF-8 is replaced, not refused.
pub fn parse_json(raw: &[u8]) -> Option<Value> {
    if raw.is_empty() {
        return None;
    }
    serde_json::from_str(&String::from_utf8_lossy(raw)).ok()
}

// ---- reading an event back ----------------------

/// One plan window as the status line reported it.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub pct: f64,
    pub resets_at: f64,
}

/// One spool file, checked again field by field.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Event {
    pub ts: f64,
    pub event: String,
    pub session: Option<String>,
    pub project: Option<String>,
    pub tool: Option<String>,
    pub agent: Option<String>,
    pub notification_type: Option<String>,
    pub pids: Option<Vec<u32>>,
    pub pid_times: Option<BTreeMap<String, u64>>,
    pub rate_limits: Option<Vec<(String, Window)>>,
}

fn pid_times(raw: Option<&Value>, pids: &[u32]) -> BTreeMap<String, u64> {
    let Some(raw) = raw.and_then(Value::as_object) else {
        return BTreeMap::new();
    };
    pids.iter()
        .filter_map(|p| {
            let key = p.to_string();
            let v = raw.get(&key)?.as_u64().filter(|v| *v > 0)?;
            Some((key, v))
        })
        .collect()
}

pub fn pids_of(raw: &Value) -> Option<Vec<u32>> {
    let list = raw.as_array()?;
    let pids: Vec<u32> = list
        .iter()
        .take(PIDS_MAX)
        .filter_map(|p| p.as_u64())
        .filter(|p| *p > 0 && *p < 1 << 31)
        .map(|p| p as u32)
        .collect();
    (!pids.is_empty()).then_some(pids)
}

/// One spool file -> a clean event, or None. Re-checks every field the hook wrote.
pub fn parse_event(raw: &[u8]) -> Option<Event> {
    if raw.len() > MAX_FILE_BYTES {
        return None;
    }
    let obj: Value = serde_json::from_slice(raw).ok()?;
    let obj = obj.as_object()?;
    if obj.get("v")?.as_u64()? != SPOOL_VERSION {
        return None;
    }
    let ts = number(obj.get("ts")?)?;
    let name = obj.get("event")?.as_str()?;
    if !(HOOK_EVENTS.contains(&name) || name == STATUS_EVENT) {
        return None;
    }
    let mut ev = Event {
        ts,
        event: name.into(),
        ..Event::default()
    };
    ev.session = obj.get("session").and_then(session_id8);
    if ev.session.is_none() && name != STATUS_EVENT {
        return None;
    }
    let text = |key: &str, max: usize| {
        obj.get(key)
            .and_then(Value::as_str)
            .map(|s| clip_text(s, max))
            .filter(|s| !s.is_empty())
    };
    ev.project = text("project", AGENT_PROJECT);
    ev.tool = text("tool", AGENT_DETAIL);
    ev.agent = text("agent", AGENT_NAME);
    ev.notification_type = obj
        .get("notification_type")
        .and_then(Value::as_str)
        .map(|s| s.chars().take(32).collect());
    if let Some(pids) = obj.get("pids").and_then(pids_of) {
        ev.pid_times = Some(pid_times(obj.get("pid_times"), &pids));
        ev.pids = Some(pids);
    }
    if let Some(limits) = obj.get("rate_limits").and_then(Value::as_object) {
        let mut clean = Vec::new();
        for window in WINDOWS {
            if let Some(w) = limits.get(window).and_then(Value::as_object)
                && let (Some(pct), Some(resets)) = (
                    w.get("pct").and_then(number),
                    w.get("resets_at").and_then(number),
                )
            {
                clean.push((
                    window.to_string(),
                    Window {
                        pct: pct.clamp(0.0, 100.0),
                        resets_at: resets,
                    },
                ));
            }
        }
        if !clean.is_empty() {
            ev.rate_limits = Some(clean);
        }
    }
    Some(ev)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const T0: f64 = 1_800_000_000.0;
    const SID: &str = "3f2a91c0-aaaa-bbbb-cccc-ddddeeeeffff";

    fn hook_json(event: &str, extra: Value) -> Value {
        let mut base = json!({"session_id": SID, "transcript_path": "/home/u/.claude/projects/x/t.jsonl",
            "cwd": "/home/u/code/bureau", "permission_mode": "default", "hook_event_name": event});
        for (k, v) in extra.as_object().unwrap() {
            base[k] = v.clone();
        }
        base
    }

    fn spool() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn files(spool: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(spool)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        v.sort();
        v
    }

    fn run_hook(spool: &Path, raw: &[u8]) {
        if let Some(obj) = parse_json(raw)
            && let Some(ev) = hook_event(&obj, T0, Some(&|| Chain::default()))
        {
            let _ = write_event(&ev, spool);
        }
    }

    #[test]
    fn the_hook_writes_whitelisted_fields_only() {
        let dir = spool();
        let obj = hook_json(
            "PermissionRequest",
            json!({"tool_name": "Bash", "tool_input": {"command": "curl SECRET-ARG"},
                   "prompt": "SECRET-PROMPT", "last_assistant_message": "SECRET-MSG",
                   "message": "SECRET-NOTE"}),
        );
        run_hook(dir.path(), obj.to_string().as_bytes());
        let [f] = files(dir.path()).try_into().unwrap();
        let text = fs::read_to_string(&f).unwrap();
        assert!(
            !text.contains("SECRET") && !text.contains("transcript") && !text.contains("/home/u")
        );
        let ev: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            ev,
            json!({"v": 1, "ts": T0, "event": "PermissionRequest", "session": "3f2a91c0",
                   "project": "bureau", "tool": "Bash"})
        );
        // Python's exact bytes: compact, floats keep their ".0".
        assert_eq!(
            text,
            r#"{"v":1,"ts":1800000000.0,"event":"PermissionRequest","session":"3f2a91c0","project":"bureau","tool":"Bash"}"#
        );
    }

    #[test]
    fn prompt_text_is_never_written() {
        let dir = spool();
        let obj = hook_json("UserPromptSubmit", json!({"prompt": "my SECRET plan"}));
        run_hook(dir.path(), obj.to_string().as_bytes());
        let text = fs::read_to_string(&files(dir.path())[0]).unwrap();
        let ev: Value = serde_json::from_str(&text).unwrap();
        let mut keys: Vec<&String> = ev.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["event", "project", "session", "ts", "v"]);
        assert!(!text.contains("SECRET"));
    }

    #[test]
    fn bad_hook_input_writes_nothing() {
        let dir = spool();
        let not_hex = hook_json("Stop", json!({"session_id": "not-hex!"})).to_string();
        let pre = hook_json("PreToolUse", json!({})).to_string();
        for raw in [
            &b""[..],
            b"not json",
            b"[1,2]",
            br#"{"hook_event_name":"Stop"}"#,
            not_hex.as_bytes(),
            pre.as_bytes(),
            b"\xff\xfe garbage",
        ] {
            run_hook(dir.path(), raw);
        }
        assert!(files(dir.path()).is_empty());
    }

    #[test]
    fn without_a_spool_folder_the_hook_does_nothing() {
        let dir = spool();
        let missing = dir.path().join("nope");
        let ev = hook_event(&hook_json("Stop", json!({})), T0, None).unwrap();
        assert_eq!(write_event(&ev, &missing).unwrap(), None);
        assert!(!missing.exists());
    }

    #[test]
    fn a_disabled_marker_stops_the_writing() {
        let dir = spool();
        fs::write(dir.path().join(DISABLED_MARKER), "").unwrap();
        let ev = hook_event(&hook_json("Stop", json!({})), T0, None).unwrap();
        assert_eq!(write_event(&ev, dir.path()).unwrap(), None);
        assert!(files(dir.path()).is_empty());
    }

    #[test]
    fn huge_input_is_drained_and_dropped() {
        let data = vec![b'x'; 5000];
        assert_eq!(read_stdin(&data[..], 1000), None);
        assert_eq!(read_stdin(&data[..], 5000).unwrap().len(), 5000);
        // a tool_response that big makes the whole line too big to keep
        let mut ev = hook_event(&hook_json("Stop", json!({})), T0, None).unwrap();
        ev.insert("junk".into(), "x".repeat(5000).into());
        let dir = spool();
        assert_eq!(write_event(&ev, dir.path()).unwrap(), None);
    }

    #[test]
    fn project_and_tool_are_clipped_utf8_safe() {
        let cwd = format!("C:\\Users\\me\\{}\\", "\u{e9}".repeat(40));
        let obj = hook_json(
            "PermissionRequest",
            json!({"cwd": cwd, "tool_name": "mcp__github__create_pull_request_review"}),
        );
        let ev = hook_event(&obj, T0, None).unwrap();
        assert_eq!(ev["project"], json!("\u{e9}".repeat(15)));
        assert!(ev["project"].as_str().unwrap().len() <= 31);
        assert!(ev["tool"].as_str().unwrap().len() <= 23);
        assert_eq!(project_name(&json!("/a/b/")), Some("b".into()));
        assert_eq!(project_name(&json!("/")), None);
        assert_eq!(project_name(&json!(5)), None);
    }

    #[test]
    fn the_session_is_its_first_eight_hex_characters() {
        assert_eq!(
            session_id8(&json!("3F2A91C0-xxxx")),
            Some("3f2a91c0".into())
        );
        assert_eq!(session_id8(&json!("  3f2a91c0")), Some("3f2a91c0".into()));
        assert_eq!(session_id8(&json!("3f2a91")), None);
        assert_eq!(session_id8(&json!("../../etc")), None);
        assert_eq!(session_id8(&json!(12345678)), None);
        assert!(is_session_id("3f2a91c0"));
        assert!(!is_session_id("3F2A91C0") && !is_session_id("3f2a91c0a") && !is_session_id(""));
    }

    #[test]
    fn the_agent_notification_and_pids_are_recorded_only_where_they_belong() {
        let chain = || Chain {
            pids: vec![30, 20],
            times: Some(vec![(30, 7)]),
        };
        let obj = hook_json(
            "Notification",
            json!({"agent": "omp", "notification_type": "idle_prompt"}),
        );
        let ev = hook_event(&obj, T0, Some(&chain)).unwrap();
        assert_eq!(ev["agent"], json!("omp"));
        assert_eq!(ev["pids"], json!([30, 20]));
        assert_eq!(ev["pid_times"], json!({"30": 7}));
        assert_eq!(ev["notification_type"], json!("idle_prompt"));
        // after every tool call: no process snapshot, so no pids
        let ev = hook_event(
            &hook_json("PostToolUse", json!({"tool_name": "Read"})),
            T0,
            Some(&chain),
        )
        .unwrap();
        assert!(!ev.contains_key("pids") && ev["tool"] == json!("Read"));
        for bad in ["a b", "x;y", "", &"a".repeat(33)] {
            let obj = hook_json("Notification", json!({"notification_type": bad}));
            assert!(
                !hook_event(&obj, T0, None)
                    .unwrap()
                    .contains_key("notification_type")
            );
        }
    }

    #[test]
    fn a_parent_must_be_older_than_its_child() {
        let created = |pid: u32| match pid {
            1 => Some(100), // the hook itself
            2 => Some(90),
            3 => Some(95), // newer than its child: pid 2 was reused
            4 => Some(10),
            _ => None,
        };
        assert_eq!(verified_times(1, &[2, 4], created), [(2, 90), (4, 10)]);
        assert_eq!(verified_times(1, &[2, 3, 4], created), [(2, 90)]);
        assert_eq!(verified_times(1, &[5, 2], created), []);
        assert_eq!(verified_times(9, &[2], created), [], "own time unknown");
    }

    #[test]
    fn rate_limits_are_clamped_and_milliseconds_become_seconds() {
        let got = rate_limits(
            &json!({"five_hour": {"used_percentage": 142.0, "resets_at": 1.8e12},
            "seven_day": {"used_percentage": 1, "resets_at": 0},
            "other": {"used_percentage": 5, "resets_at": 5}}),
        )
        .unwrap();
        assert_eq!(
            Value::Object(got),
            json!({"five_hour": {"pct": 100.0, "resets_at": 1.8e9}})
        );
        assert!(rate_limits(&json!({"five_hour": {"used_percentage": "x"}})).is_none());
        assert!(rate_limits(&json!(3)).is_none());
    }

    fn status() -> Value {
        json!({"session_id": SID, "cwd": "/x/bureau", "model": {"id": "claude-opus", "display_name": "Opus"},
            "rate_limits": {"five_hour": {"used_percentage": 42.4, "resets_at": T0 + 7200.0},
                            "seven_day": {"used_percentage": 18, "resets_at": T0 + 401000.0}}})
    }

    #[test]
    fn the_status_line_records_usage_and_prints_a_default_line() {
        assert_eq!(default_line(&status()), "Opus \u{b7} 5h 42% \u{b7} 7d 18%");
        let ev = status_event(&status(), T0).unwrap();
        assert_eq!(ev["event"], json!("StatusLine"));
        assert_eq!(ev["session"], json!("3f2a91c0"));
        assert_eq!(
            ev["rate_limits"],
            json!({"five_hour": {"pct": 42.4, "resets_at": T0 + 7200.0},
                   "seven_day": {"pct": 18.0, "resets_at": T0 + 401000.0}})
        );
        let mut no_limits = status();
        no_limits.as_object_mut().unwrap().remove("rate_limits");
        assert!(status_event(&no_limits, T0).is_none());
        assert_eq!(default_line(&no_limits), "Opus");
        assert_eq!(default_line(&json!({"model": "sonnet"})), "sonnet");
        assert_eq!(default_line(&json!(null)), "Claude");
        // Python's round(): halves to the even number
        let half = json!({"rate_limits": {"five_hour": {"used_percentage": 42.5, "resets_at": 5}}});
        assert_eq!(default_line(&half), "Claude \u{b7} 5h 42%");
    }

    #[test]
    fn what_the_hook_wrote_is_read_back_by_the_tracker() {
        let chain = || Chain {
            pids: vec![10, 20],
            times: Some(vec![(10, 5), (20, 4)]),
        };
        let ev = hook_event(
            &hook_json("Stop", json!({"agent": "omp"})),
            T0,
            Some(&chain),
        )
        .unwrap();
        let raw = serde_json::to_vec(&ev).unwrap();
        let back = parse_event(&raw).unwrap();
        assert_eq!(back.session.as_deref(), Some("3f2a91c0"));
        assert_eq!((back.event.as_str(), back.ts), ("Stop", T0));
        assert_eq!(back.pids, Some(vec![10, 20]));
        assert_eq!(back.pid_times.unwrap()["20"], 4);
        assert_eq!(back.agent.as_deref(), Some("omp"));
    }

    #[test]
    fn pids_in_spool_files_are_checked() {
        let base = |extra: Value| {
            let mut v = json!({"v": 1, "ts": T0, "event": "Stop", "session": "3f2a91c0"});
            v["pids"] = extra;
            serde_json::to_vec(&v).unwrap()
        };
        assert_eq!(
            parse_event(&base(json!([1, 22, 333]))).unwrap().pids,
            Some(vec![1, 22, 333])
        );
        assert_eq!(
            parse_event(&base(json!([true, -1, 0, 2147483648u64, "7", 1.5, 8])))
                .unwrap()
                .pids,
            Some(vec![8])
        );
        assert!(parse_event(&base(json!("1,2"))).unwrap().pids.is_none());
        assert!(parse_event(&base(json!([]))).unwrap().pids.is_none());
        let many: Vec<u32> = (1..40).collect();
        assert_eq!(
            parse_event(&base(json!(many))).unwrap().pids.unwrap().len(),
            PIDS_MAX
        );
    }

    #[test]
    fn spool_files_are_distrusted() {
        let ok = json!({"v": 1, "ts": T0, "event": "UserPromptSubmit", "session": "cccccccc"});
        assert!(parse_event(ok.to_string().as_bytes()).is_some());
        let big = format!("{{\"v\":1,{}}}", " ".repeat(5000));
        for bad in [
            big.as_str(),
            "{not json",
            r#"{"v":1,"ts":1,"event":"rm -rf"}"#,
            r#"{"v":2,"ts":1,"event":"Stop","session":"cccccccc"}"#,
            r#"{"v":1,"ts":1,"event":"Stop","session":"../../etc"}"#,
            r#"{"v":1,"ts":"1","event":"Stop","session":"cccccccc"}"#,
            r#"{"v":1,"ts":1e999,"event":"Stop","session":"cccccccc"}"#,
            r#"{"v":1,"ts":1,"event":"Stop"}"#,
        ] {
            assert!(parse_event(bad.as_bytes()).is_none(), "{bad}");
        }
        // a usage reading needs no session
        assert!(
            parse_event(br#"{"v":1,"ts":1,"event":"StatusLine","rate_limits":{"five_hour":{"pct":150,"resets_at":9}}}"#)
                .unwrap()
                .rate_limits
                .unwrap()[0]
                .1
                .pct
                == 100.0
        );
        // deep nesting is an error, not a stack overflow
        let deep = format!("{}1{}", "[".repeat(5000), "]".repeat(5000));
        assert!(parse_event(deep.as_bytes()).is_none());
    }

    #[test]
    fn the_names_the_hook_picks_are_the_ones_the_pruner_knows() {
        let dir = spool();
        let ev = hook_event(&hook_json("Stop", json!({})), T0, None).unwrap();
        let path = write_event(&ev, dir.path()).unwrap().unwrap();
        assert!(is_spool_file(path.file_name().unwrap().to_str().unwrap()));
        assert!(is_spool_file(".00000000000000000001-0123abcd.json.tmp"));
        assert!(
            !is_spool_file("evil.json") && !is_spool_file("00000000000000000001-0123ABCD.json")
        );
    }

    #[test]
    fn old_files_and_stray_temporary_files_are_pruned() {
        let dir = spool();
        let old = dir.path().join("00000000000000000001-0123abcd.json");
        let tmp = dir.path().join(".x.json.tmp");
        let keep = dir.path().join("notes.txt");
        for p in [&old, &tmp, &keep] {
            fs::write(p, "{}").unwrap();
        }
        let now = unix_seconds();
        assert_eq!(
            prune(dir.path(), now, MAX_AGE_S, false),
            0,
            "nothing is old yet"
        );
        assert_eq!(
            prune(dir.path(), now + MAX_AGE_S + 60.0, MAX_AGE_S, true),
            1,
            "temp only"
        );
        assert!(old.exists() && !tmp.exists());
        assert_eq!(
            prune(dir.path(), now + MAX_AGE_S + 60.0, MAX_AGE_S, false),
            1
        );
        assert!(!old.exists() && keep.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_spool_folder_is_refused() {
        let dir = spool();
        let real = dir.path().join("real");
        fs::create_dir(&real).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let ev = hook_event(&hook_json("Stop", json!({})), T0, None).unwrap();
        assert!(write_event(&ev, &link).is_err());
        assert!(fs::read_dir(&real).unwrap().next().is_none());
    }
}
