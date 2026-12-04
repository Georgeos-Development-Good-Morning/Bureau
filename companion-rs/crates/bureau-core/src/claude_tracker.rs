//! What each AI agent session is doing, and Claude's plan usage (providers/common/claude.py
//! `ClaudeTracker`). The hooks (`claude.rs`) drop small files in a spool folder; this drains it
//! once a second and keeps a state per session:
//!
//! ```text
//! UserPromptSubmit                                     -> working
//! PermissionRequest / Notification(permission_prompt)  -> permission (detail: tool name)
//! PermissionRequest(AskUserQuestion) / Notification(elicitation_dialog) -> question
//! PostToolUse (after a permission or question)         -> working
//! Notification(idle_prompt)                            -> input
//! Stop                                                 -> done (dropped after 10 min)
//! SessionEnd                                           -> removed
//! ```
//!
//! A session that has only started (no prompt yet) isn't shown. Sessions with no event for 30
//! minutes are dropped (a session waiting for you, 8 hours). Spool files are distrusted: bigger
//! than 4 KB, malformed, from the future or older than 30 minutes, they are ignored, and every
//! file is deleted once read. The sessions are also kept in `claude-state.json` (the Python
//! companion's file, in its format) so a restart doesn't forget a session that is waiting.
//!
//! Unlike Python this keeps at most `MAX_TRACKED` sessions (a flood of made-up session ids from
//! the spool can't make the companion grow without bound) and reads the state file at most
//! `STATE_MAX_BYTES` deep.
//!
//! Not ported yet: the token totals (`claude_tokens.py`) and the extra usage source (omp).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::actions::ActionError;
use crate::claude::{
    AGENT_MAX_BYTES, Event, MAX_AGE_S, MAX_FILE_BYTES, MAX_SPOOL_SCAN, PIDS_MAX, PROJECT_MAX_BYTES,
    STATUS_EVENT, TOOL_MAX_BYTES, WINDOWS, Window, clip_text, is_link, is_session_id, number,
    parse_event, prune, refuse_link, session_id8, spool_dir,
};
use crate::feed::{Feed, Payload, Policy};
use crate::protocol::Welcome;

/// Rows on the board.
pub const MAX_SESSIONS: usize = 4;
/// Spool files read per drain.
pub const MAX_PER_TICK: usize = 200;
/// Beyond this, the oldest are deleted unread.
pub const MAX_SPOOL_FILES: usize = 2000;
pub const DONE_TTL_S: f64 = 10.0 * 60.0;
/// A session waiting for you stays this long without an event.
pub const IDLE_MAX_AGE_S: f64 = 8.0 * 3600.0;
/// A light alert for a wait older than this (replayed) is skipped.
pub const ALERT_FRESH_S: f64 = 60.0;
pub const RESEND_S: f64 = 60.0;
/// Clock skew allowed for an event's timestamp.
pub const FUTURE_SLACK_S: f64 = 300.0;
pub const PRUNE_EVERY_S: f64 = 60.0;
/// Sessions kept at all; beyond it the one longest silent is let go (a session with nothing to
/// show first).
pub const MAX_TRACKED: usize = 256;
pub const STATE_MAX_BYTES: u64 = 1 << 20;
const MAX_ALERTS: usize = 256;
pub const DEFAULT_AGENT: &str = "Claude";
/// Two usage alerts are at least this far apart (reading time), however the window's reset time
/// moves: a reading that alternates between two reset times must not make the lights flash again
/// and again.
pub const USAGE_ALERT_GAP_S: f64 = 20.0;
/// The same session's terminal is raised at most this often (a board that asks every second
/// could otherwise land keystrokes meant for a permission prompt).
pub const SHOW_GAP: Duration = Duration::from_secs(5);
pub const MODEL_WINDOW: &str = "seven_day_model";
const LABEL_MAX_BYTES: usize = 31;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Permission,
    Question,
    Input,
    Working,
    Done,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Question => "question",
            Self::Input => "input",
            Self::Working => "working",
            Self::Done => "done",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "permission" => Self::Permission,
            "question" => Self::Question,
            "input" => Self::Input,
            "working" => Self::Working,
            "done" => Self::Done,
            _ => return None,
        })
    }

    /// Most urgent first.
    fn rank(self) -> u8 {
        self as u8
    }

    /// Someone has to answer.
    fn waiting(self) -> bool {
        matches!(self, Self::Permission | Self::Question)
    }
}

/// Which terminal window a session is in: for "Show on PC" and for noticing that you are
/// already looking at it. The real one is Windows only; elsewhere nothing is available.
pub trait Focus: Send + Sync {
    fn available(&self) -> bool;
    /// The process that owns the window in front.
    fn foreground_pid(&self) -> Option<u32>;
    /// Is `pid` still the process the hook saw (same creation time)?
    fn matches_process(&self, pid: u32, times: &BTreeMap<String, u64>) -> bool;
    /// The real thing only believes a process id that has a recorded creation time.
    fn needs_times(&self) -> bool {
        true
    }
    /// Brings the terminal window of a process chain to the front. Blocking.
    fn show(&self, pids: &[u32], times: &BTreeMap<String, u64>) -> Result<(), ActionError>;
}

/// No window support: no "Show" button, and the foreground check never clears anything.
pub struct NoFocus;

impl Focus for NoFocus {
    fn available(&self) -> bool {
        false
    }
    fn foreground_pid(&self) -> Option<u32> {
        None
    }
    fn matches_process(&self, _pid: u32, _times: &BTreeMap<String, u64>) -> bool {
        false
    }
    fn show(&self, _pids: &[u32], _times: &BTreeMap<String, u64>) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeConfig {
    pub enabled: bool,
    pub spool: PathBuf,
    /// Where sessions and usage are kept between restarts; None: in memory only.
    pub state: Option<PathBuf>,
    /// When a session starts needing you, these lights change colour for 5 s (`flash_on`: for
    /// which states).
    pub flash_lights: Vec<String>,
    pub flash_on: Vec<State>,
    /// The current session (5-hour window) reaching this % flashes them red, once per window;
    /// 0: never.
    pub usage_alert_pct: u32,
    /// A finished turn flashes the lights only if still waiting this many seconds later and
    /// its terminal isn't in front; permission requests and questions flash at once.
    pub done_delay_s: f64,
}

impl ClaudeConfig {
    pub const DEFAULT_DONE_DELAY_S: f64 = 30.0;

    pub fn new(spool: PathBuf) -> Self {
        Self {
            enabled: true,
            spool,
            state: None,
            flash_lights: Vec::new(),
            flash_on: vec![State::Permission, State::Question, State::Input],
            usage_alert_pct: 0,
            done_delay_s: Self::DEFAULT_DONE_DELAY_S,
        }
    }

    /// The `[claude]` table of config.toml, read as config.py does. `dir` is the config folder.
    pub fn from_config(rest: &toml::Table, dir: &Path) -> Self {
        let mut cfg = Self::new(spool_dir(dir));
        let table = rest.get("claude").and_then(toml::Value::as_table);
        let Some(table) = table.filter(|t| t.get("enabled") == Some(&toml::Value::Boolean(true)))
        else {
            cfg.enabled = false;
            return cfg;
        };
        cfg.state = Some(dir.join("claude-state.json"));
        cfg.flash_lights = match table.get("flash_lights") {
            Some(toml::Value::String(s)) if !s.is_empty() => vec![s.clone()], // "desk" means ["desk"]
            Some(toml::Value::Array(a)) => a
                .iter()
                .filter_map(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        };
        if let Some(v) = table.get("flash_on") {
            cfg.flash_on = v
                .as_array()
                .map(|a| a.iter().filter_map(|s| s.as_str()).collect::<Vec<_>>())
                .unwrap_or_default()
                .into_iter()
                .filter_map(State::parse)
                .filter(|s| matches!(s, State::Permission | State::Question | State::Input))
                .collect();
        }
        if !cfg.flash_lights.is_empty() {
            let pct = match table.get("usage_alert_pct") {
                Some(toml::Value::Integer(n)) => *n,
                Some(toml::Value::Float(f)) if f.is_finite() => f.trunc() as i64,
                _ => 90,
            };
            cfg.usage_alert_pct = pct.clamp(0, 100) as u32;
        }
        cfg.done_delay_s = match table.get("done_delay_s") {
            Some(toml::Value::Integer(n)) => (*n as f64).clamp(0.0, 3600.0),
            Some(toml::Value::Float(f)) if f.is_finite() => f.clamp(0.0, 3600.0),
            _ => Self::DEFAULT_DONE_DELAY_S,
        };
        cfg
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Session {
    id: String,
    project: Option<String>,
    /// None: started, nothing to show yet.
    state: Option<State>,
    detail: Option<String>,
    /// When it entered `state`.
    since: f64,
    /// Last event of any kind.
    last: f64,
    /// Which AI tool ("omp"); None: Claude Code.
    agent: Option<String>,
    /// The hook's parent processes, nearest first.
    pids: Option<Vec<u32>>,
    /// The `since` of a state whose terminal was in front: no longer news.
    acked: Option<f64>,
    /// Windows creation time of each usable pid.
    pid_times: BTreeMap<String, u64>,
}

/// How a window's pace is read: its length, how far back the recent rate looks, how much
/// history that needs, and (without any) how far into the window the average starts to count.
fn pace_of(window: &str) -> Option<(f64, f64, f64, f64)> {
    match window {
        "five_hour" => Some((5.0 * 3600.0, 90.0 * 60.0, 10.0 * 60.0, 20.0 * 60.0)),
        "seven_day" => Some((7.0 * 86400.0, 24.0 * 3600.0, 2.0 * 3600.0, 6.0 * 3600.0)),
        _ => None,
    }
}

/// A reading older than this says nothing about the pace now.
const PACE_STALE_S: f64 = 15.0 * 60.0;
/// Readings kept per window.
const HISTORY_MAX: usize = 240;
/// At most one reading a minute unless the percentage moved.
const HISTORY_EVERY_S: f64 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forecast {
    /// At this rate it reaches 100 % in this many seconds, before it resets.
    Eta(i64),
    /// At this rate it doesn't, or the rate is zero.
    Lasts,
}

/// Where a usage window is heading, from its readings `(when, pct, resets_at)`; None: too early
/// to tell. The rate is the recent one (readings of this window within the look-back, at least
/// `min_span` apart); with no such history, the average since the window began once it has
/// run for a while.
pub fn forecast(
    samples: &[(f64, f64, f64)],
    pct: f64,
    resets_at: f64,
    now: f64,
    window: &str,
) -> Option<Forecast> {
    let (length, lookback, min_span, min_elapsed) = pace_of(window)?;
    if pct >= 100.0 {
        return Some(Forecast::Eta(0));
    }
    let mine: Vec<&(f64, f64, f64)> = samples
        .iter()
        .filter(|s| (s.2 - resets_at).abs() < 600.0 && now - lookback <= s.0 && s.0 <= now + 60.0)
        .collect();
    let (mut when, mut pct) = (now, pct);
    let rate = if mine.len() >= 2 && mine[mine.len() - 1].0 - mine[0].0 >= min_span {
        let (first, last) = (mine[0], mine[mine.len() - 1]);
        when = last.0;
        pct = last.1;
        Some((last.1 - first.1) / (last.0 - first.0))
    } else {
        let elapsed = now - (resets_at - length);
        (elapsed >= min_elapsed && pct > 0.0).then(|| pct / elapsed)
    };
    let rate = rate?;
    if rate <= 0.0 {
        return Some(Forecast::Lasts);
    }
    let hits = when + (100.0 - pct) / rate;
    if hits >= resets_at {
        return Some(Forecast::Lasts);
    }
    Some(Forecast::Eta((hits - now).max(0.0) as i64))
}

fn window_ok(w: &Value) -> Option<Window> {
    let w = w.as_object()?;
    Some(Window {
        pct: number(w.get("pct")?)?,
        resets_at: number(w.get("resets_at")?)?,
    })
}

fn state_pids(raw: &Value) -> Option<Vec<u32>> {
    let list = raw.as_array()?;
    if list.len() > PIDS_MAX {
        return None;
    }
    list.iter()
        .map(|p| {
            p.as_u64()
                .filter(|p| *p > 0 && *p < 1 << 31)
                .map(|p| p as u32)
        })
        .collect()
}

/// A saved row, if every field is what it should be; None drops it.
fn session_from_state(row: &Value) -> Option<Session> {
    let row = row.as_object()?;
    let id = row.get("id")?.as_str()?;
    if session_id8(&Value::String(id.into())).as_deref() != Some(id) {
        return None;
    }
    let state = match row.get("state")? {
        Value::Null => None,
        Value::String(s) => Some(State::parse(s)?),
        _ => return None,
    };
    // The file is ours but may have been edited: the same cleaning and limits as a hook's event.
    let text = |key: &str, max: usize| match row.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(s)) => Some(Some(clip_text(s, max)).filter(|c| !c.is_empty())),
        _ => None,
    };
    let pids = match row.get("pids") {
        None | Some(Value::Null) => None,
        Some(v) => Some(state_pids(v)?),
    };
    let acked = match row.get("acked") {
        None | Some(Value::Null) => None,
        Some(v) => Some(number(v)?),
    };
    let pid_times = pids
        .as_deref()
        .map(|p| {
            let mut times = BTreeMap::new();
            if let Some(map) = row.get("pid_times").and_then(Value::as_object) {
                for pid in p {
                    if let Some(t) = map.get(&pid.to_string()).and_then(Value::as_u64)
                        && t > 0
                    {
                        times.insert(pid.to_string(), t);
                    }
                }
            }
            times
        })
        .unwrap_or_default();
    Some(Session {
        id: id.to_string(),
        project: text("project", PROJECT_MAX_BYTES)?,
        state,
        detail: text("detail", TOOL_MAX_BYTES)?,
        since: number(row.get("since")?)?,
        last: number(row.get("last")?)?,
        agent: text("agent", AGENT_MAX_BYTES)?,
        pids,
        acked,
        pid_times,
    })
}

fn session_to_state(s: &Session) -> Value {
    json!({
        "id": s.id,
        "project": s.project,
        "state": s.state.map(State::as_str),
        "detail": s.detail,
        "since": s.since,
        "last": s.last,
        "agent": s.agent,
        "pids": s.pids,
        "acked": s.acked,
        "pid_times": s.pids.as_ref().map(|_| s.pid_times.clone()),
    })
}

fn window_value(w: &Window) -> Value {
    json!({"pct": w.pct, "resets_at": w.resets_at})
}

pub struct Tracker {
    config: ClaudeConfig,
    focus: Arc<dyn Focus>,
    sessions: HashMap<String, Session>,
    /// The plan-wide windows.
    usage: Vec<(String, Window)>,
    usage_ts: f64,
    /// A weekly limit on one model: only another source reports it, kept on its own.
    model_usage: Option<(Window, String)>,
    model_ts: f64,
    last_event: Option<f64>,
    started: bool,
    last_sig: Option<String>,
    last_sent: f64,
    last_prune: f64,
    /// (session, state, when) that started needing you.
    alerts: Vec<(String, State, f64)>,
    usage_alert: bool,
    usage_alerted_for: Option<f64>,
    /// When (reading time) the last usage alert was raised; not kept between restarts.
    usage_alert_ts: Option<f64>,
    hist: HashMap<String, Vec<(f64, f64, f64)>>,
}

impl Tracker {
    pub fn new(config: ClaudeConfig, focus: Arc<dyn Focus>) -> Self {
        Self {
            config,
            focus,
            sessions: HashMap::new(),
            usage: Vec::new(),
            usage_ts: 0.0,
            model_usage: None,
            model_ts: 0.0,
            last_event: None,
            started: false,
            last_sig: None,
            last_sent: 0.0,
            last_prune: f64::NEG_INFINITY,
            alerts: Vec::new(),
            usage_alert: false,
            usage_alerted_for: None,
            usage_alert_ts: None,
            hist: HashMap::new(),
        }
    }

    pub fn capabilities(&self) -> Vec<&'static str> {
        if self.config.enabled {
            vec!["claude"]
        } else {
            Vec::new()
        }
    }

    pub fn spool(&self) -> &Path {
        &self.config.spool
    }

    /// Makes the spool folder (owner-only) so the hooks start writing, and picks up the
    /// sessions and usage the companion knew before it restarted.
    pub fn start(&mut self) -> std::io::Result<()> {
        self.started = true;
        let spool = &self.config.spool;
        refuse_link(spool)?;
        if !spool.exists() {
            if let Err(e) = crate::private::create_private_dir(spool)
                && !spool.is_dir()
            {
                return Err(e);
            }
            refuse_link(spool)?;
        }
        self.load_state();
        Ok(())
    }

    // ---- kept between restarts -------------------------------------------------------
    // A Claude Code session waiting for you sends nothing, so one the companion forgot when it
    // restarted would stay off the board until its next prompt.
    fn load_state(&mut self) {
        let Some(path) = self.config.state.clone() else {
            return;
        };
        if !path.is_file() || refuse_link(&path).is_err() {
            return;
        }
        let Some(text) = crate::text::read_capped(&path, STATE_MAX_BYTES) else {
            tracing::debug!("ignoring the saved claude state: unreadable or too big");
            return;
        };
        let Ok(raw) = serde_json::from_str::<Value>(&text) else {
            tracing::debug!("ignoring the saved claude state: not JSON");
            return;
        };
        let Some(raw) = raw.as_object() else {
            return;
        };
        if let Some(rows) = raw.get("sessions").and_then(Value::as_array) {
            for row in rows.iter().take(MAX_TRACKED) {
                if let Some(s) = session_from_state(row)
                    && self.sessions.len() < MAX_TRACKED
                {
                    self.sessions.entry(s.id.clone()).or_insert(s);
                }
            }
        }
        let ts = raw.get("usage_ts").and_then(number);
        if let (Some(usage), Some(ts)) = (raw.get("usage").and_then(Value::as_object), ts)
            && ts > self.usage_ts
        {
            let kept: Vec<(String, Window)> = WINDOWS
                .iter()
                .filter_map(|k| Some((k.to_string(), window_ok(usage.get(*k)?)?)))
                .collect();
            if !kept.is_empty() {
                self.usage = kept;
                self.usage_ts = ts;
            }
        }
        let mts = raw.get("model_ts").and_then(number);
        if let (Some(model), Some(mts)) = (raw.get("model_usage"), mts)
            && mts > self.model_ts
            && let Some(w) = window_ok(model)
            && let Some(label) = model.get("label").and_then(Value::as_str)
        {
            self.model_usage = Some((w, clip_text(label, LABEL_MAX_BYTES)));
            self.model_ts = mts;
        }
        self.usage_alerted_for = raw.get("usage_alerted_for").and_then(number);
    }

    fn save_state(&self) {
        let Some(path) = &self.config.state else {
            return;
        };
        let mut sessions: Vec<&Session> = self.sessions.values().collect();
        sessions.sort_by(|a, b| a.id.cmp(&b.id));
        let usage: Value = if self.usage.is_empty() {
            Value::Null
        } else {
            Value::Object(
                self.usage
                    .iter()
                    .map(|(k, w)| (k.clone(), window_value(w)))
                    .collect(),
            )
        };
        let model = self
            .model_usage
            .as_ref()
            .map(|(w, label)| json!({"pct": w.pct, "resets_at": w.resets_at, "label": label}));
        let data = json!({
            "sessions": sessions.into_iter().map(session_to_state).collect::<Vec<_>>(),
            "usage": usage, "usage_ts": self.usage_ts,
            "model_usage": model, "model_ts": self.model_ts,
            "usage_alerted_for": self.usage_alerted_for,
        });
        let result = refuse_link(path)
            .and_then(|()| crate::atomic::write(path, data.to_string().as_bytes()));
        if let Err(e) = result {
            tracing::debug!("couldn't save the claude state: {:?}", e.kind());
        }
    }

    // ---- spool -------------------------------------------------------------------
    /// Reads (and deletes) up to `MAX_PER_TICK` spool files, oldest first, and applies them.
    /// Returns how many events were applied.
    pub fn drain(&mut self, now: f64, delete: bool) -> usize {
        let spool = self.config.spool.clone();
        if refuse_link(&spool).is_err() {
            return 0;
        }
        let Ok(entries) = fs::read_dir(&spool) else {
            return 0;
        };
        let mut names: Vec<String> = entries
            .take(MAX_SPOOL_SCAN)
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.ends_with(".json") && !n.starts_with('.'))
            .collect();
        names.sort();
        if delete && names.len() > MAX_SPOOL_FILES {
            let excess = names.len() - MAX_SPOOL_FILES;
            for name in &names[..excess] {
                let _ = fs::remove_file(spool.join(name));
            }
            tracing::warn!("claude spool had {} files; dropped the oldest", names.len());
            names.drain(..excess);
        }
        if delete && now - self.last_prune >= PRUNE_EVERY_S {
            self.last_prune = now;
            prune(&spool, now, MAX_AGE_S, true); // .json files are all read (and aged) below
        }
        let mut events: Vec<(f64, String, Event)> = Vec::new();
        for name in names.into_iter().take(MAX_PER_TICK) {
            let path = spool.join(&name);
            let raw = read_spool_file(&path);
            if delete {
                let _ = fs::remove_file(&path);
            }
            let Some(ev) = raw.as_deref().and_then(parse_event) else {
                continue;
            };
            if now - ev.ts > MAX_AGE_S || ev.ts - now > FUTURE_SLACK_S {
                continue;
            }
            events.push((ev.ts, name, ev));
        }
        events.sort_by(|a, b| {
            a.0.partial_cmp(&b.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
        });
        let n = events.len();
        for (_, _, ev) in &events {
            self.apply(ev);
        }
        n
    }

    // ---- state machine -----------------------------------------------------------
    pub fn apply(&mut self, ev: &Event) {
        let (ts, name) = (ev.ts, ev.event.as_str());
        self.last_event = Some(self.last_event.unwrap_or(ts).max(ts));
        let sid = ev.session.clone();
        if name == STATUS_EVENT {
            if let Some(limits) = &ev.rate_limits {
                let plan: Vec<(String, Window)> = limits
                    .iter()
                    .filter(|(k, _)| k != MODEL_WINDOW)
                    .cloned()
                    .collect();
                if !plan.is_empty() && ts >= self.usage_ts {
                    self.check_usage_alert(&plan, ts);
                    self.note_history(&plan, ts);
                    self.usage = plan;
                    self.usage_ts = ts;
                }
            }
            if let Some(s) = sid.as_ref().and_then(|id| self.sessions.get_mut(id)) {
                s.last = s.last.max(ts);
            }
            return;
        }
        let Some(sid) = sid else { return };
        if name == "SessionEnd" {
            self.sessions.remove(&sid);
            return;
        }
        if !self.sessions.contains_key(&sid) {
            self.make_room();
            self.sessions.insert(
                sid.clone(),
                Session {
                    id: sid.clone(),
                    project: None,
                    state: None,
                    detail: None,
                    since: ts,
                    last: ts,
                    agent: None,
                    pids: None,
                    acked: None,
                    pid_times: BTreeMap::new(),
                },
            );
        }
        let flash_on = self.config.flash_on.clone();
        let Some(s) = self.sessions.get_mut(&sid) else {
            return;
        };
        if let Some(p) = &ev.project {
            s.project = Some(p.clone());
        }
        if let Some(a) = &ev.agent {
            s.agent = Some(a.clone());
        }
        if let Some(pids) = &ev.pids {
            s.pids = Some(pids.clone());
            s.pid_times = ev.pid_times.clone().unwrap_or_default();
        }
        s.last = s.last.max(ts);
        let mut new_alert = None;
        let mut enter = |s: &mut Session, state: State, detail: Option<&str>| {
            if s.state != Some(state) {
                s.state = Some(state);
                s.since = ts;
                s.detail = None;
                if flash_on.contains(&state) {
                    new_alert = Some((s.id.clone(), state, ts)); // it starts needing you
                }
            }
            if state == State::Permission
                && let Some(d) = detail
            {
                s.detail = Some(d.to_string());
            }
        };
        match name {
            "UserPromptSubmit" => enter(s, State::Working, None),
            "PermissionRequest" => {
                if ev.tool.as_deref() == Some("AskUserQuestion") {
                    enter(s, State::Question, None);
                } else {
                    enter(s, State::Permission, ev.tool.as_deref());
                }
            }
            "Notification" => match ev.notification_type.as_deref() {
                Some("permission_prompt") if s.state != Some(State::Question) => {
                    enter(s, State::Permission, None);
                }
                Some("elicitation_dialog" | "elicitation_url_dialog") => {
                    enter(s, State::Question, None);
                }
                Some("idle_prompt") if !s.state.is_some_and(State::waiting) => {
                    enter(s, State::Input, None);
                }
                _ => {}
            },
            "PostToolUse" => {
                if s.state.is_none_or(State::waiting) {
                    enter(s, State::Working, None);
                }
            }
            "Stop" => enter(s, State::Done, None),
            _ => {} // SessionStart (also sent on resume/clear/compact) and SubagentStop: liveness only
        }
        if let Some(alert) = new_alert {
            if self.alerts.len() >= MAX_ALERTS {
                self.alerts.remove(0);
            }
            self.alerts.push(alert);
        }
    }

    /// Room for one more session: let the longest silent go (one with nothing to show first),
    /// so made-up session ids can't grow the table without bound.
    fn make_room(&mut self) {
        while self.sessions.len() >= MAX_TRACKED {
            let victim = self
                .sessions
                .values()
                .min_by(|a, b| {
                    (a.state.is_some(), a.last)
                        .partial_cmp(&(b.state.is_some(), b.last))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|s| s.id.clone());
            match victim {
                Some(id) => self.sessions.remove(&id),
                None => break,
            };
        }
    }

    pub fn expire(&mut self, now: f64) {
        self.sessions.retain(|_, s| {
            // A session waiting for you can sit untouched for hours (Claude Code sends nothing
            // meanwhile); anything else that falls silent that long has ended without saying so.
            let max_age = if s.state == Some(State::Input) {
                IDLE_MAX_AGE_S
            } else {
                MAX_AGE_S
            };
            !(now - s.last > max_age
                || (s.state == Some(State::Done) && now - s.since > DONE_TTL_S))
        });
    }

    // ---- payload ------------------------------------------------------------------
    /// The `claude` message's data, per PROTOCOL.md.
    pub fn payload(&self, now: f64) -> Payload {
        let mut shown: Vec<(State, &Session)> = self
            .sessions
            .values()
            .filter(|s| s.state.is_some())
            .map(|s| (self.shown_state(s), s))
            .collect();
        // Most urgent state first; waiting ones longest-waiting first, the others newest first.
        shown.sort_by(|a, b| {
            let key = |(state, s): &(State, &Session)| {
                let since = if state.rank() <= State::Input.rank() {
                    s.since
                } else {
                    -s.since
                };
                (state.rank(), since)
            };
            let (ka, kb) = (key(a), key(b));
            ka.0.cmp(&kb.0)
                .then(ka.1.partial_cmp(&kb.1).unwrap_or(std::cmp::Ordering::Equal))
                .then_with(|| a.1.id.cmp(&b.1.id))
        });
        let mut sessions = Vec::new();
        for (state, s) in shown.into_iter().take(MAX_SESSIONS) {
            let mut row = Map::new();
            row.insert("id".into(), s.id.clone().into());
            row.insert(
                "agent".into(),
                s.agent
                    .clone()
                    .unwrap_or_else(|| DEFAULT_AGENT.into())
                    .into(),
            );
            if let Some(p) = &s.project {
                row.insert("project".into(), p.clone().into());
            }
            row.insert("state".into(), state.as_str().into());
            if state == State::Permission
                && let Some(d) = &s.detail
            {
                row.insert("detail".into(), d.clone().into());
            }
            row.insert("age_s".into(), age(now - s.since).into());
            if self.can_show(s) {
                row.insert("can_show".into(), true.into()); // "Show on PC" can find its window
            }
            sessions.push(Value::Object(row));
        }
        let mut data = Map::new();
        let mut usage = Map::new();
        for window in WINDOWS {
            let Some((_, w)) = self.usage.iter().find(|(k, _)| k == window) else {
                continue;
            };
            if w.resets_at > now {
                let mut entry = Map::new();
                entry.insert("pct".into(), (w.pct.round_ties_even() as i64).into());
                entry.insert("resets_in_s".into(), ((w.resets_at - now) as i64).into());
                self.add_pace(&mut entry, window, w, now);
                usage.insert(window.into(), Value::Object(entry));
            }
        }
        let plan_known = !usage.is_empty();
        if let Some((m, label)) = &self.model_usage
            && m.resets_at > now
            && !label.is_empty()
        {
            usage.insert(
                MODEL_WINDOW.into(),
                json!({"label": label, "pct": m.pct.round_ties_even() as i64,
                       "resets_in_s": (m.resets_at - now) as i64}),
            );
        }
        if !usage.is_empty() {
            let since = if plan_known {
                self.usage_ts
            } else {
                self.model_ts
            };
            usage.insert("age_s".into(), age(now - since).into());
            data.insert("usage".into(), Value::Object(usage));
        }
        data.insert("sessions".into(), Value::Array(sessions));
        data
    }

    // ---- pace ----------------------------------------------------------------------
    /// Keeps the plan windows' readings (a minute apart, or when the percentage moves).
    fn note_history(&mut self, plan: &[(String, Window)], ts: f64) {
        for (window, w) in plan {
            if pace_of(window).is_none() {
                continue;
            }
            let hist = self.hist.entry(window.clone()).or_default();
            if let Some(last) = hist.last()
                && ts - last.0 < HISTORY_EVERY_S
                && (last.1 - w.pct).abs() < 0.05
            {
                continue;
            }
            hist.push((ts, w.pct, w.resets_at));
            if hist.len() > HISTORY_MAX {
                hist.remove(0);
            }
        }
    }

    /// `eta_s` / `lasts` for a plan window, when the reading is fresh enough to say.
    fn add_pace(&self, entry: &mut Map<String, Value>, window: &str, w: &Window, now: f64) {
        if pace_of(window).is_none() || now - self.usage_ts > PACE_STALE_S {
            return;
        }
        let empty = Vec::new();
        let hist = self.hist.get(window).unwrap_or(&empty);
        match forecast(hist, w.pct, w.resets_at, now, window) {
            Some(Forecast::Eta(s)) => {
                entry.insert("eta_s".into(), s.into());
            }
            Some(Forecast::Lasts) => {
                entry.insert("lasts".into(), true.into());
            }
            None => {}
        }
    }

    // ---- the terminal window ------------------------------------------------------------
    fn focused(&self, s: &Session, fg: Option<u32>) -> bool {
        match (fg, &s.pids) {
            (Some(fg), Some(pids)) => {
                pids.contains(&fg) && self.focus.matches_process(fg, &s.pid_times)
            }
            _ => false,
        }
    }

    fn can_show(&self, s: &Session) -> bool {
        s.pids.as_ref().is_some_and(|p| !p.is_empty())
            && self.focus.available()
            && (!self.focus.needs_times() || !s.pid_times.is_empty())
    }

    /// A session whose terminal is in front has been seen: what it waits with is acknowledged
    /// (an alert still to come is dropped, a finished turn stops being news).
    fn check_focus(&mut self) {
        if !self.focus.available() {
            return;
        }
        let Some(fg) = self.focus.foreground_pid() else {
            return;
        };
        let seen: Vec<String> = self
            .sessions
            .values()
            .filter(|s| self.focused(s, Some(fg)))
            .map(|s| s.id.clone())
            .collect();
        for id in seen {
            if let Some(s) = self.sessions.get_mut(&id) {
                s.acked = Some(s.since);
            }
        }
    }

    /// What the board is told: a finished turn (`input`) whose terminal was in front is `done`,
    /// so the Home tile and Standby stop calling for you. Permission requests and questions stay
    /// until they are answered.
    fn shown_state(&self, s: &Session) -> State {
        let state = s.state.unwrap_or(State::Done);
        if state == State::Input && s.acked == Some(s.since) {
            State::Done
        } else {
            state
        }
    }

    /// What "Show on PC" needs for a session: its process ids and when they were created, from
    /// what its own hooks recorded. Errors: "unknown id" for a session this tracker doesn't
    /// know, "not supported" without a known terminal or off Windows.
    pub fn show_target(&self, sid: &str) -> Result<(Vec<u32>, BTreeMap<String, u64>), ActionError> {
        let s = is_session_id(sid)
            .then(|| self.sessions.get(sid))
            .flatten()
            .ok_or(ActionError::new("unknown id"))?;
        if !self.can_show(s) {
            return Err(ActionError::new("not supported"));
        }
        Ok((s.pids.clone().unwrap_or_default(), s.pid_times.clone()))
    }

    /// The payload minus the ever-changing ages, to tell a real change from time passing.
    fn signature(data: &Payload) -> String {
        let usage: Value = data
            .get("usage")
            .and_then(Value::as_object)
            .map(|u| {
                Value::Object(
                    u.iter()
                        .filter(|(k, _)| k.as_str() != "age_s")
                        .map(|(k, v)| (k.clone(), v.get("pct").cloned().unwrap_or(Value::Null)))
                        .collect(),
                )
            })
            .unwrap_or_else(|| json!({}));
        let rows: Vec<Value> = data["sessions"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|r| {
                        Value::Object(
                            r.as_object()
                                .into_iter()
                                .flatten()
                                .filter(|(k, _)| k.as_str() != "age_s")
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        json!([usage, rows]).to_string()
    }

    /// Blocking (local files). The payload to send now, or None when nothing changed and the
    /// last one went out less than a minute ago.
    pub fn update(&mut self, now: f64) -> Option<Payload> {
        if !self.started
            && let Err(e) = self.start()
        {
            tracing::debug!("claude spool: {:?}", e.kind());
        }
        self.drain(now, true);
        self.expire(now);
        self.check_focus();
        let data = self.payload(now);
        let sig = Self::signature(&data);
        if self.last_sig.as_deref() == Some(sig.as_str()) && now - self.last_sent < RESEND_S {
            return None;
        }
        self.last_sig = Some(sig);
        self.last_sent = now;
        self.save_state(); // something changed: a restart picks up from here
        Some(data)
    }

    /// `(session, state)` for each session that started needing you (a state in `flash_on`) in
    /// the last `ALERT_FRESH_S`, since the last call. A permission request or a question is here
    /// at once; a finished turn (`input`) after `done_delay_s`, and only if the session is still
    /// in that state. Not here: a session whose terminal is in front (you are looking at it), a
    /// state sent again or restored after a restart (isn't new), one replayed from the spool
    /// after the companion was down (a question answered long ago).
    pub fn take_alerts(&mut self, now: f64) -> Vec<(String, State)> {
        let fg = if self.focus.available() {
            self.focus.foreground_pid()
        } else {
            None
        };
        let (mut ready, mut waiting) = (Vec::new(), Vec::new());
        for (sid, state, ts) in std::mem::take(&mut self.alerts) {
            let Some(s) = self.sessions.get(&sid) else {
                continue; // gone
            };
            if s.state != Some(state) || s.since != ts {
                continue; // answered, or on to something else
            }
            if s.acked == Some(ts) || self.focused(s, fg) {
                continue;
            }
            let delay = if state.waiting() {
                0.0
            } else {
                self.config.done_delay_s
            };
            let due = ts + delay;
            if delay > 0.0 && now < due {
                waiting.push((sid, state, ts));
            } else if now - due <= ALERT_FRESH_S {
                ready.push((sid, state));
            }
        }
        self.alerts = waiting;
        ready
    }

    /// True once when the current session (5-hour window) reached `usage_alert_pct`.
    pub fn take_usage_alert(&mut self) -> bool {
        std::mem::take(&mut self.usage_alert)
    }

    /// Did the 5-hour window reach the line? Once per window (by its reset time), whatever
    /// readings come after, even across companion restarts (kept in the state file).
    fn check_usage_alert(&mut self, plan: &[(String, Window)], ts: f64) {
        let limit = f64::from(self.config.usage_alert_pct);
        let Some((_, new)) = plan.iter().find(|(k, _)| k == "five_hour") else {
            return;
        };
        if limit == 0.0 || new.pct < limit {
            return;
        }
        if self
            .usage_alerted_for
            .is_some_and(|f| (f - new.resets_at).abs() < 600.0)
        {
            return;
        }
        if self
            .usage_alert_ts
            .is_some_and(|t| (ts - t).abs() < USAGE_ALERT_GAP_S)
        {
            return; // too close to the last one; the next reading asks again
        }
        self.usage_alerted_for = Some(new.resets_at);
        self.usage_alert_ts = Some(ts);
        self.usage_alert = true;
    }

    /// A new connection: the next `update` sends whatever the state is.
    pub fn resend(&mut self) {
        self.last_sig = None;
    }

    /// For `bureau doctor`: how the spool looks, without consuming it.
    pub fn doctor(&self, now: f64) -> Vec<(&'static str, String)> {
        let mut out = vec![(
            "spool exists",
            if self.config.spool.is_dir() {
                "yes"
            } else {
                "no"
            }
            .to_string(),
        )];
        if !self.config.spool.is_dir() {
            return out;
        }
        let mut peek = Tracker::new(self.config.clone(), Arc::new(NoFocus));
        peek.config.state = None;
        peek.drain(now, false);
        peek.expire(now);
        let pending = fs::read_dir(&self.config.spool)
            .map(|d| {
                d.flatten()
                    .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
                    .count()
            })
            .unwrap_or(0);
        out.push(("pending events", pending.to_string()));
        out.push((
            "last event",
            peek.last_event
                .map_or("none in the last 30 min".to_string(), |t| {
                    format!("{} s ago", (now - t).max(0.0) as i64)
                }),
        ));
        let data = peek.payload(now);
        out.push((
            "sessions",
            data["sessions"].as_array().map_or(0, Vec::len).to_string(),
        ));
        out.push(("usage known", data.contains_key("usage").to_string()));
        out
    }
}

fn age(seconds: f64) -> i64 {
    (seconds as i64).max(0)
}

/// One spool file: only a regular file (not a link) of at most `MAX_FILE_BYTES`.
fn read_spool_file(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if is_link(&meta) || !meta.is_file() || meta.len() > MAX_FILE_BYTES as u64 {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut raw = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .ok()?;
    Some(raw)
}

/// The tracker shared by the feed (once a second) and the `agent` action.
pub struct Claude {
    tracker: Mutex<Tracker>,
    focus: Arc<dyn Focus>,
    enabled: bool,
    /// When each session was last shown (only sessions this tracker knows get an entry).
    shown: Mutex<HashMap<String, Instant>>,
}

impl Claude {
    pub fn new(config: ClaudeConfig, focus: Arc<dyn Focus>) -> Self {
        Self {
            enabled: config.enabled,
            tracker: Mutex::new(Tracker::new(config, focus.clone())),
            focus,
            shown: Mutex::default(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn lock(&self) -> MutexGuard<'_, Tracker> {
        self.tracker.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Makes the spool folder now, so the hooks write from the first moment.
    pub fn start(&self) {
        if let Err(e) = self.lock().start() {
            tracing::warn!("couldn't prepare the claude spool folder: {:?}", e.kind());
        }
    }

    /// "Show on PC". Blocking. The window is found from the process ids this session's own hooks
    /// recorded, never from anything the board sent (it names only the session).
    pub fn show(&self, sid: &str) -> Result<(), ActionError> {
        self.show_at(sid, Instant::now())
    }

    /// `show` at a given moment. The same session is shown at most once per `SHOW_GAP`: "too
    /// soon" otherwise.
    fn show_at(&self, sid: &str, now: Instant) -> Result<(), ActionError> {
        let (pids, times) = self.lock().show_target(sid)?;
        {
            let mut shown = self.shown.lock().unwrap_or_else(|e| e.into_inner());
            if shown
                .get(sid)
                .is_some_and(|t| now.saturating_duration_since(*t) < SHOW_GAP)
            {
                return Err(ActionError::new("too soon"));
            }
            shown.retain(|_, t| now.saturating_duration_since(*t) < SHOW_GAP);
            shown.insert(sid.to_string(), now);
        }
        // Not under the lock: raising a window can take a moment.
        self.focus.show(&pids, &times)
    }
}

/// Hands each round's alerts on: `(session, state)` pairs and whether the usage line was reached.
pub type AlertSink = Arc<dyn Fn(&[(String, State)], bool) + Send + Sync>;

/// Agent sessions and usage. Local files only, so every second; the tracker returns nothing
/// when there is nothing new (feeds.py `ClaudeFeed`). Each round also hands its alerts on.
pub struct ClaudeFeed {
    claude: Arc<Claude>,
    alert: Option<AlertSink>,
}

impl ClaudeFeed {
    pub fn new(claude: Arc<Claude>, alert: Option<AlertSink>) -> Self {
        Self { claude, alert }
    }
}

impl Feed for ClaudeFeed {
    fn name(&self) -> &'static str {
        "claude"
    }

    fn policy(&self) -> Policy {
        Policy {
            always: true,
            ..Policy::new(Duration::from_secs(1))
        }
    }

    fn capabilities(&self) -> Vec<&'static str> {
        self.claude.lock().capabilities()
    }

    fn begin(&mut self, _welcome: &Welcome) {
        self.claude.lock().resend();
    }

    fn read(&mut self) -> Result<Option<Payload>, String> {
        Ok(self.claude.lock().update(crate::claude::now_seconds()))
    }

    fn after(&mut self) -> Vec<crate::feed::Outgoing> {
        let (alerts, usage) = {
            let mut t = self.claude.lock();
            let now = crate::claude::now_seconds();
            (t.take_alerts(now), t.take_usage_alert())
        };
        if let Some(sink) = &self.alert {
            let alerts: Vec<(String, State)> = alerts;
            sink(&alerts, usage);
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::{Chain, hook_event, write_event};

    const T0: f64 = 1_800_000_000.0;
    const SID: &str = "1e98f4c7";

    struct FakeFocus {
        front: Mutex<Option<u32>>,
        can: bool,
        shown: Mutex<Vec<Vec<u32>>>,
        result: Result<(), ActionError>,
    }

    impl FakeFocus {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                front: Mutex::new(None),
                can: true,
                shown: Mutex::default(),
                result: Ok(()),
            })
        }
    }

    impl Focus for FakeFocus {
        fn available(&self) -> bool {
            self.can
        }
        fn foreground_pid(&self) -> Option<u32> {
            *self.front.lock().unwrap()
        }
        fn matches_process(&self, _pid: u32, _times: &BTreeMap<String, u64>) -> bool {
            true
        }
        fn needs_times(&self) -> bool {
            false
        }
        fn show(&self, pids: &[u32], _times: &BTreeMap<String, u64>) -> Result<(), ActionError> {
            self.shown.lock().unwrap().push(pids.to_vec());
            self.result
        }
    }

    fn config(spool: &Path) -> ClaudeConfig {
        ClaudeConfig::new(spool.to_path_buf())
    }

    fn tracker(spool: &Path) -> Tracker {
        Tracker::new(config(spool), Arc::new(NoFocus))
    }

    fn hook(event: &str, sid: &str, extra: Value) -> Value {
        let mut v = json!({"session_id": sid, "cwd": r"E:\Wampoon\htdocs\fire-api", "hook_event_name": event});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    }

    fn emit(spool: &Path, event: &str, ts: f64, extra: Value) {
        emit_for(spool, event, SID, ts, extra);
    }

    fn emit_for(spool: &Path, event: &str, sid: &str, ts: f64, extra: Value) {
        let ev = hook_event(&hook(event, sid, extra), ts, None).unwrap();
        write_event(&ev, spool).unwrap();
        // names are time-ordered; make sure two events in the same nanosecond tick still differ
        std::thread::sleep(Duration::from_millis(1));
    }

    fn ev(name: &str, ts: f64, extra: impl FnOnce(&mut Event)) -> Event {
        let mut e = Event {
            ts,
            event: name.into(),
            session: Some(SID.into()),
            ..Event::default()
        };
        extra(&mut e);
        e
    }

    fn rows(t: &Tracker, now: f64) -> Vec<Value> {
        t.payload(now)["sessions"].as_array().unwrap().clone()
    }

    #[test]
    fn the_state_machine_follows_the_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let spool = dir.path();
        let mut t = tracker(spool);
        emit(spool, "SessionStart", T0, json!({"source": "startup"}));
        t.drain(T0, true);
        assert!(rows(&t, T0).is_empty(), "nothing to show before a prompt");

        emit(spool, "UserPromptSubmit", T0 + 1.0, json!({}));
        t.drain(T0 + 1.0, true);
        assert_eq!(
            rows(&t, T0 + 5.0),
            [
                json!({"id": SID, "agent": "Claude", "project": "fire-api", "state": "working", "age_s": 4})
            ]
        );

        emit(
            spool,
            "PermissionRequest",
            T0 + 10.0,
            json!({"tool_name": "Bash", "tool_input": {"command": "ls"}}),
        );
        emit(
            spool,
            "Notification",
            T0 + 16.0,
            json!({"notification_type": "permission_prompt"}),
        );
        t.drain(T0 + 16.0, true);
        let row = &rows(&t, T0 + 20.0)[0];
        assert_eq!(
            (
                row["state"].clone(),
                row["detail"].clone(),
                row["age_s"].clone()
            ),
            (json!("permission"), json!("Bash"), json!(10))
        );

        emit(
            spool,
            "PostToolUse",
            T0 + 30.0,
            json!({"tool_name": "Bash"}),
        );
        t.drain(T0 + 30.0, true);
        let row = &rows(&t, T0 + 30.0)[0];
        assert!(row["state"] == "working" && row.get("detail").is_none());

        emit(spool, "Stop", T0 + 40.0, json!({}));
        t.drain(T0 + 40.0, true);
        assert_eq!(rows(&t, T0 + 40.0)[0]["state"], "done");
        emit(
            spool,
            "Notification",
            T0 + 100.0,
            json!({"notification_type": "idle_prompt"}),
        );
        t.drain(T0 + 100.0, true);
        assert_eq!(rows(&t, T0 + 100.0)[0]["state"], "input");

        emit(spool, "SessionEnd", T0 + 200.0, json!({"reason": "exit"}));
        t.drain(T0 + 200.0, true);
        assert!(rows(&t, T0 + 200.0).is_empty() && t.sessions.is_empty());
    }

    #[test]
    fn a_question_is_not_a_permission() {
        let mut t = tracker(Path::new("."));
        t.apply(&ev("UserPromptSubmit", T0, |_| {}));
        t.apply(&ev("PermissionRequest", T0 + 5.0, |e| {
            e.tool = Some("AskUserQuestion".into())
        }));
        t.apply(&ev("Notification", T0 + 6.0, |e| {
            e.notification_type = Some("permission_prompt".into())
        }));
        t.apply(&ev("Notification", T0 + 7.0, |e| {
            e.notification_type = Some("idle_prompt".into())
        }));
        let row = &rows(&t, T0 + 9.0)[0];
        assert_eq!(
            *row,
            json!({"id": SID, "agent": "Claude", "state": "question", "age_s": 4}),
            "no detail, still a question"
        );
        t.apply(&ev("PostToolUse", T0 + 20.0, |_| {}));
        assert_eq!(rows(&t, T0 + 20.0)[0]["state"], "working");
        t.apply(&ev("Notification", T0 + 21.0, |e| {
            e.notification_type = Some("elicitation_dialog".into())
        }));
        assert_eq!(rows(&t, T0 + 21.0)[0]["state"], "question");
    }

    #[test]
    fn urgent_sessions_come_first_and_only_four_are_shown() {
        let mut t = tracker(Path::new("."));
        let add = |t: &mut Tracker, sid: &str, name: &str, ts: f64, tool: Option<&str>| {
            t.apply(&Event {
                ts,
                event: name.into(),
                session: Some(sid.into()),
                tool: tool.map(Into::into),
                ..Event::default()
            });
        };
        add(&mut t, "aaaaaaa1", "UserPromptSubmit", T0, None);
        add(&mut t, "aaaaaaa2", "UserPromptSubmit", T0 + 1.0, None);
        add(&mut t, "aaaaaaa3", "Stop", T0 + 2.0, None);
        add(
            &mut t,
            "aaaaaaa4",
            "PermissionRequest",
            T0 + 3.0,
            Some("Bash"),
        );
        add(
            &mut t,
            "aaaaaaa5",
            "PermissionRequest",
            T0 + 4.0,
            Some("AskUserQuestion"),
        );
        let ids: Vec<String> = rows(&t, T0 + 5.0)
            .iter()
            .map(|r| r["id"].as_str().unwrap().into())
            .collect();
        // permission, question, then working newest first; the done one is cut
        assert_eq!(ids, ["aaaaaaa4", "aaaaaaa5", "aaaaaaa2", "aaaaaaa1"]);
    }

    #[test]
    fn done_decays_and_idle_sessions_expire() {
        let mut t = tracker(Path::new("."));
        t.apply(&ev("Stop", T0, |_| {}));
        t.expire(T0 + DONE_TTL_S - 1.0);
        assert_eq!(t.sessions.len(), 1);
        t.expire(T0 + DONE_TTL_S + 1.0);
        assert!(t.sessions.is_empty());
        t.apply(&ev("UserPromptSubmit", T0, |_| {}));
        t.expire(T0 + MAX_AGE_S + 1.0);
        assert!(t.sessions.is_empty());
    }

    #[test]
    fn a_session_waiting_for_you_outlives_the_silent_session_cut_off() {
        let mut t = tracker(Path::new("."));
        t.apply(&ev("UserPromptSubmit", T0, |_| {}));
        t.apply(&ev("Notification", T0 + 60.0, |e| {
            e.notification_type = Some("idle_prompt".into())
        }));
        let late = T0 + 60.0 + MAX_AGE_S + 1.0;
        t.expire(late);
        assert_eq!(rows(&t, late)[0]["state"], "input");
        t.expire(T0 + 60.0 + IDLE_MAX_AGE_S + 1.0);
        assert!(t.sessions.is_empty());
    }

    #[test]
    fn events_are_applied_in_timestamp_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = tracker(dir.path());
        // written in the wrong order: the prompt (earlier) must be applied first
        emit(dir.path(), "Stop", T0 + 5.0, json!({}));
        emit(dir.path(), "UserPromptSubmit", T0 + 1.0, json!({}));
        t.drain(T0 + 6.0, true);
        assert_eq!(rows(&t, T0 + 6.0)[0]["state"], "done");
    }

    #[test]
    fn spool_hygiene() {
        let dir = tempfile::tempdir().unwrap();
        let spool = dir.path();
        let mut t = tracker(spool);
        let put = |name: &str, body: String| fs::write(spool.join(name), body).unwrap();
        put(
            "00000000000000000001-big.json",
            format!("{{\"v\":1,{}}}", " ".repeat(5000)),
        );
        put("00000000000000000002-bad.json", "{not json".into());
        put(
            "00000000000000000003-wrong.json",
            r#"{"v":1,"ts":1,"event":"rm -rf"}"#.into(),
        );
        for (name, ts) in [("4-old", T0 - 31.0 * 60.0), ("5-future", T0 + 3600.0)] {
            put(
                &format!("0000000000000000000{name}.json"),
                json!({"v": 1, "ts": ts, "event": "UserPromptSubmit", "session": "cccccccc"})
                    .to_string(),
            );
        }
        put(
            "00000000000000000006-noid.json",
            json!({"v": 1, "ts": T0, "event": "UserPromptSubmit", "session": "../../etc"})
                .to_string(),
        );
        #[cfg(unix)]
        {
            let target = dir.path().join("outside");
            fs::create_dir(&target).unwrap();
            let target = target.join("outside.json");
            fs::write(
                &target,
                json!({"v": 1, "ts": T0, "event": "UserPromptSubmit", "session": "dddddddd"})
                    .to_string(),
            )
            .unwrap();
            std::os::unix::fs::symlink(&target, spool.join("00000000000000000007-link.json"))
                .unwrap();
            assert_eq!(t.drain(T0, true), 0);
            assert!(target.exists(), "the link is removed, not its target");
        }
        #[cfg(not(unix))]
        assert_eq!(t.drain(T0, true), 0);
        assert!(t.sessions.is_empty());
        let left: Vec<_> = fs::read_dir(spool)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_file())
            .collect();
        assert!(left.is_empty(), "every file is deleted once read: {left:?}");
    }

    #[test]
    fn a_drain_is_capped_per_tick() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = tracker(dir.path());
        for n in 0..MAX_PER_TICK + 10 {
            let ev = hook_event(
                &hook("UserPromptSubmit", &format!("{n:08x}"), json!({})),
                T0,
                None,
            )
            .unwrap();
            write_event(&ev, dir.path()).unwrap();
        }
        assert_eq!(t.drain(T0, true), MAX_PER_TICK);
        let left = || fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(left(), 10);
        assert_eq!(t.drain(T0, true), 10);
    }

    #[test]
    fn a_flood_of_made_up_sessions_is_bounded() {
        let mut t = tracker(Path::new("."));
        for n in 0..MAX_TRACKED * 3 {
            t.apply(&Event {
                ts: T0 + n as f64,
                event: "SessionStart".into(),
                session: Some(format!("{n:08x}")),
                ..Event::default()
            });
        }
        assert_eq!(t.sessions.len(), MAX_TRACKED);
        // a real session that is working is not pushed out by ones that have only started
        t.apply(&ev("UserPromptSubmit", T0 + 1.0e6, |_| {}));
        for n in 0..MAX_TRACKED {
            t.apply(&Event {
                ts: T0 + 1.0e6 + 1.0 + n as f64,
                event: "SessionStart".into(),
                session: Some(format!("{:08x}", 0x1000_0000 + n)),
                ..Event::default()
            });
        }
        assert_eq!(t.sessions.len(), MAX_TRACKED);
        assert_eq!(rows(&t, T0 + 2.0e6)[0]["id"], SID);
    }

    #[test]
    fn a_flood_of_files_keeps_only_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = tracker(dir.path());
        for n in 0..MAX_SPOOL_FILES + 5 {
            fs::write(dir.path().join(format!("{n:020}-00000000.json")), "{}").unwrap();
        }
        t.drain(T0, true);
        assert!(fs::read_dir(dir.path()).unwrap().count() <= MAX_SPOOL_FILES - MAX_PER_TICK);
    }

    #[test]
    fn nothing_new_is_sent_only_once_a_minute() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = tracker(dir.path());
        assert_eq!(
            t.update(T0).map(Value::Object),
            Some(json!({"sessions": []}))
        );
        assert!(t.update(T0 + 1.0).is_none());
        emit(dir.path(), "UserPromptSubmit", T0 + 2.0, json!({}));
        assert_eq!(
            t.update(T0 + 2.0).unwrap()["sessions"][0]["state"],
            "working"
        );
        assert!(t.update(T0 + 3.0).is_none(), "only the age changed");
        assert!(t.update(T0 + 62.0).is_some(), "a minute since the last one");
        t.resend();
        assert!(t.update(T0 + 63.0).is_some(), "a new connection");
    }

    #[test]
    fn the_tracker_makes_a_private_spool() {
        let dir = tempfile::tempdir().unwrap();
        let spool = dir.path().join("s");
        let mut t = tracker(&spool);
        assert!(t.update(T0).is_some());
        assert!(spool.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&spool).unwrap().permissions().mode() & 0o077,
                0
            );
        }
    }

    #[test]
    fn usage_windows() {
        let mut t = tracker(Path::new("."));
        let status = |ts: f64, five: f64, seven: f64| Event {
            ts,
            event: STATUS_EVENT.into(),
            rate_limits: Some(vec![
                (
                    "five_hour".into(),
                    Window {
                        pct: five,
                        resets_at: T0 + 7200.0,
                    },
                ),
                (
                    "seven_day".into(),
                    Window {
                        pct: seven,
                        resets_at: T0 + 401_000.0,
                    },
                ),
            ]),
            ..Event::default()
        };
        t.apply(&status(T0, 42.4, 18.0));
        let data = t.payload(T0 + 10.0);
        assert_eq!(data["usage"]["five_hour"]["pct"], 42);
        assert_eq!(data["usage"]["five_hour"]["resets_in_s"], 7190);
        assert_eq!(data["usage"]["age_s"], 10);
        // an older reading doesn't replace a newer one
        t.apply(&status(T0 - 100.0, 99.0, 99.0));
        assert_eq!(t.payload(T0 + 10.0)["usage"]["five_hour"]["pct"], 42);
        // a window that has reset is dropped
        let data = t.payload(T0 + 8000.0);
        assert!(
            data["usage"].get("five_hour").is_none() && data["usage"].get("seven_day").is_some()
        );
        assert!(
            t.payload(T0 + 500_000.0).get("usage").is_none(),
            "never zeros"
        );
        // Python rounds halves to even
        t.apply(&status(T0 + 1.0, 42.5, 0.5));
        assert_eq!(t.payload(T0 + 2.0)["usage"]["five_hour"]["pct"], 42);
        assert_eq!(t.payload(T0 + 2.0)["usage"]["seven_day"]["pct"], 0);
    }

    // ---- the forecast ----------------------------------------------------------------
    #[test]
    fn forecast_from_recent_readings() {
        let reset = T0 + 3.0 * 3600.0;
        let samples = [(T0 - 1800.0, 20.0, reset), (T0, 30.0, reset)];
        // 10 % per half hour: 70 % to go is 3.5 h, but the window resets in 3 h
        assert_eq!(
            forecast(&samples, 30.0, reset, T0, "five_hour"),
            Some(Forecast::Lasts)
        );
        let fast = [(T0 - 1800.0, 20.0, reset), (T0, 60.0, reset)];
        assert_eq!(
            forecast(&fast, 60.0, reset, T0, "five_hour"),
            Some(Forecast::Eta(1800))
        );
    }

    #[test]
    fn forecast_falls_back_to_the_pace_since_the_window_began() {
        let reset = T0 + 3600.0; // 4 h into the window: 90 % in 14400 s
        assert_eq!(
            forecast(&[], 90.0, reset, T0, "five_hour"),
            Some(Forecast::Eta(1600))
        );
        assert_eq!(
            forecast(&[], 80.0, reset, T0, "five_hour"),
            Some(Forecast::Lasts)
        );
    }

    #[test]
    fn forecast_unknown_when_too_early_or_empty() {
        let reset = T0 + 5.0 * 3600.0 - 60.0; // 1 minute in
        assert_eq!(forecast(&[], 10.0, reset, T0, "five_hour"), None);
        assert_eq!(
            forecast(&[], 0.0, T0 + 3600.0, T0, "five_hour"),
            None,
            "no use yet: no rate"
        );
        assert_eq!(forecast(&[], 10.0, reset, T0, "nonsense"), None);
    }

    #[test]
    fn forecast_full_and_flat() {
        let reset = T0 + 3600.0;
        assert_eq!(
            forecast(&[], 100.0, reset, T0, "five_hour"),
            Some(Forecast::Eta(0))
        );
        let flat = [(T0 - 1800.0, 20.0, reset), (T0, 20.0, reset)];
        assert_eq!(
            forecast(&flat, 20.0, reset, T0, "five_hour"),
            Some(Forecast::Lasts)
        );
    }

    #[test]
    fn the_payload_carries_the_forecast() {
        let mut t = tracker(Path::new("."));
        let reset = T0 + 3600.0;
        for (ts, pct) in [(T0 - 1800.0, 20.0), (T0, 60.0)] {
            t.apply(&Event {
                ts,
                event: STATUS_EVENT.into(),
                rate_limits: Some(vec![(
                    "five_hour".into(),
                    Window {
                        pct,
                        resets_at: reset,
                    },
                )]),
                ..Event::default()
            });
        }
        assert_eq!(t.payload(T0)["usage"]["five_hour"]["eta_s"], 1800);
        // a reading older than 15 minutes says nothing about the pace now
        assert!(
            t.payload(T0 + 1000.0)["usage"]["five_hour"]
                .get("eta_s")
                .is_none()
        );
    }

    // ---- alerts, the terminal in front, show -------------------------------------------
    fn with_focus(focus: Arc<FakeFocus>, delay: f64) -> Tracker {
        let mut cfg = config(Path::new("."));
        cfg.done_delay_s = delay;
        cfg.flash_lights = vec!["desk".into()];
        Tracker::new(cfg, focus)
    }

    fn idle(ts: f64, sid: &str) -> Event {
        Event {
            ts,
            event: "Notification".into(),
            session: Some(sid.into()),
            notification_type: Some("idle_prompt".into()),
            ..Event::default()
        }
    }

    #[test]
    fn a_finished_turn_alerts_only_after_the_delay() {
        let mut t = with_focus(FakeFocus::new(), 30.0);
        t.apply(&ev("UserPromptSubmit", T0, |_| {}));
        t.apply(&idle(T0 + 5.0, SID));
        assert!(t.take_alerts(T0 + 5.0).is_empty());
        assert!(t.take_alerts(T0 + 34.0).is_empty());
        assert_eq!(t.take_alerts(T0 + 36.0), [(SID.to_string(), State::Input)]);
        assert!(t.take_alerts(T0 + 40.0).is_empty(), "once");
    }

    #[test]
    fn a_session_that_goes_on_before_the_delay_never_alerts() {
        let mut t = with_focus(FakeFocus::new(), 30.0);
        t.apply(&idle(T0, SID));
        t.apply(&ev("UserPromptSubmit", T0 + 10.0, |_| {}));
        assert!(t.take_alerts(T0 + 60.0).is_empty());
    }

    #[test]
    fn permission_and_question_stay_immediate_whatever_the_delay() {
        let mut t = with_focus(FakeFocus::new(), 300.0);
        t.apply(&ev("PermissionRequest", T0, |e| {
            e.tool = Some("Bash".into())
        }));
        t.apply(&Event {
            session: Some("aaaaaaa2".into()),
            tool: Some("AskUserQuestion".into()),
            ..ev("PermissionRequest", T0, |_| {})
        });
        let mut got = t.take_alerts(T0);
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            got,
            [
                (SID.to_string(), State::Permission),
                ("aaaaaaa2".to_string(), State::Question)
            ]
        );
    }

    #[test]
    fn a_replayed_finished_turn_is_still_too_old() {
        let mut t = with_focus(FakeFocus::new(), 30.0);
        t.apply(&idle(T0 - 600.0, SID));
        assert!(t.take_alerts(T0).is_empty());
    }

    #[test]
    fn states_not_in_flash_on_do_not_alert() {
        let mut cfg = config(Path::new("."));
        cfg.flash_on = vec![State::Permission];
        let mut t = Tracker::new(cfg, Arc::new(NoFocus));
        t.apply(&idle(T0, SID));
        assert!(t.take_alerts(T0 + 100.0).is_empty());
    }

    #[test]
    fn the_terminal_in_front_clears_the_alert_and_the_waiting() {
        let focus = FakeFocus::new();
        let mut t = with_focus(focus.clone(), 30.0);
        let pids = |mut e: Event| {
            e.pids = Some(vec![500, 600]);
            e
        };
        t.apply(&pids(ev("UserPromptSubmit", T0, |_| {})));
        t.apply(&pids(idle(T0 + 1.0, SID)));
        assert_eq!(rows(&t, T0 + 2.0)[0]["state"], "input");
        *focus.front.lock().unwrap() = Some(600); // you looked at the terminal
        t.update(T0 + 10.0);
        assert_eq!(
            rows(&t, T0 + 11.0)[0]["state"],
            "done",
            "no longer calling for you"
        );
        *focus.front.lock().unwrap() = Some(999);
        assert!(t.take_alerts(T0 + 60.0).is_empty());
        t.apply(&ev("UserPromptSubmit", T0 + 70.0, |_| {})); // a new turn...
        t.apply(&idle(T0 + 80.0, SID));
        assert_eq!(rows(&t, T0 + 81.0)[0]["state"], "input", "...is news again");
        assert_eq!(t.take_alerts(T0 + 111.0), [(SID.to_string(), State::Input)]);
    }

    #[test]
    fn a_blocked_session_is_not_demoted_by_looking_at_it() {
        let focus = FakeFocus::new();
        *focus.front.lock().unwrap() = Some(600);
        let mut t = with_focus(focus, 30.0);
        t.apply(&ev("PermissionRequest", T0, |e| {
            e.tool = Some("Bash".into());
            e.pids = Some(vec![600]);
        }));
        t.update(T0 + 1.0);
        assert_eq!(rows(&t, T0 + 2.0)[0]["state"], "permission");
        assert!(
            t.take_alerts(T0 + 2.0).is_empty(),
            "no flash: it is open in front of you"
        );
    }

    #[test]
    fn without_window_support_nothing_is_cleared() {
        let focus = Arc::new(FakeFocus {
            front: Mutex::new(Some(600)),
            can: false,
            shown: Mutex::default(),
            result: Ok(()),
        });
        let mut t = with_focus(focus, 0.0);
        t.apply(&idle(T0, SID));
        t.apply(&ev("Notification", T0, |e| {
            e.notification_type = Some("idle_prompt".into());
            e.pids = Some(vec![600]);
        }));
        t.update(T0 + 1.0);
        let row = &rows(&t, T0 + 1.0)[0];
        assert_eq!(row["state"], "input");
        assert!(row.get("can_show").is_none());
    }

    #[test]
    fn the_ordering_rule_holds_when_a_session_is_shown_as_done() {
        let focus = FakeFocus::new();
        *focus.front.lock().unwrap() = Some(600);
        let mut t = with_focus(focus, 30.0);
        t.apply(&Event {
            pids: Some(vec![600]),
            ..idle(T0, SID)
        });
        t.apply(&Event {
            session: Some("bbbbbbb2".into()),
            ..ev("UserPromptSubmit", T0 + 1.0, |_| {})
        });
        t.update(T0 + 2.0);
        let states: Vec<String> = rows(&t, T0 + 3.0)
            .iter()
            .map(|r| r["state"].as_str().unwrap().into())
            .collect();
        assert_eq!(states, ["working", "done"]);
    }

    #[test]
    fn the_same_session_is_shown_at_most_once_every_five_seconds() {
        let focus = FakeFocus::new();
        let mut cfg = config(Path::new("."));
        cfg.state = None;
        let claude = Claude::new(cfg, focus.clone());
        {
            let mut t = claude.lock();
            for sid in [SID, "aaaaaaa2"] {
                t.apply(&Event {
                    session: Some(sid.into()),
                    pids: Some(vec![10]),
                    ..ev("PermissionRequest", T0, |e| e.tool = Some("Bash".into()))
                });
            }
        }
        let t0 = Instant::now();
        assert_eq!(claude.show_at(SID, t0), Ok(()));
        assert_eq!(
            claude.show_at(SID, t0 + Duration::from_secs(1)),
            Err(ActionError::new("too soon"))
        );
        assert_eq!(
            claude.show_at(SID, t0 + Duration::from_millis(4999)),
            Err(ActionError::new("too soon")),
            "asking again does not extend the wait"
        );
        assert_eq!(
            claude.show_at("aaaaaaa2", t0 + Duration::from_secs(1)),
            Ok(()),
            "another session is independent"
        );
        assert_eq!(claude.show_at(SID, t0 + Duration::from_secs(5)), Ok(()));
        assert_eq!(focus.shown.lock().unwrap().len(), 3);
        assert_eq!(
            claude.show_at("deadbeef", t0),
            Err(ActionError::new("unknown id")),
            "unknown ids leave no entry"
        );
        assert_eq!(claude.shown.lock().unwrap().len(), 2);
    }

    #[test]
    fn show_looks_the_session_up_and_hands_its_windows_to_the_focus() {
        let focus = FakeFocus::new();
        let mut cfg = config(Path::new("."));
        cfg.state = None;
        let claude = Claude::new(cfg, focus.clone());
        {
            let mut t = claude.lock();
            t.apply(&ev("PermissionRequest", T0, |e| {
                e.tool = Some("Bash".into());
                e.pids = Some(vec![10, 20, 30]);
            }));
            t.apply(&Event {
                session: Some("aaaaaaa2".into()),
                tool: Some("Bash".into()),
                ..ev("PermissionRequest", T0, |_| {}) // no pids recorded
            });
        }
        assert_eq!(claude.show(SID), Ok(()));
        assert_eq!(*focus.shown.lock().unwrap(), [vec![10, 20, 30]]);
        assert_eq!(claude.show("deadbeef"), Err(ActionError::new("unknown id")));
        assert_eq!(
            claude.show("aaaaaaa2"),
            Err(ActionError::new("not supported"))
        );
        // malformed ids never reach the table
        for bad in [
            "",
            "1E98F4C7",
            "1e98f4c7-aaaa",
            "../../x",
            "1e98f4c",
            " 1e98f4c7",
        ] {
            assert_eq!(
                claude.show(bad),
                Err(ActionError::new("unknown id")),
                "{bad:?}"
            );
        }
        assert_eq!(focus.shown.lock().unwrap().len(), 1);
    }

    #[test]
    fn what_focus_refuses_reaches_the_board() {
        let focus = Arc::new(FakeFocus {
            front: Mutex::new(None),
            can: true,
            shown: Mutex::default(),
            result: Err(ActionError::new("not found")),
        });
        let claude = Claude::new(config(Path::new(".")), focus);
        claude
            .lock()
            .apply(&ev("Stop", T0, |e| e.pids = Some(vec![5])));
        assert_eq!(claude.show(SID), Err(ActionError::new("not found")));
    }

    #[test]
    fn only_sessions_that_can_be_shown_say_so() {
        let mut t = with_focus(FakeFocus::new(), 30.0);
        t.apply(&ev("PermissionRequest", T0, |e| {
            e.tool = Some("Bash".into());
            e.pids = Some(vec![10]);
        }));
        t.apply(&Event {
            session: Some("aaaaaaa2".into()),
            ..ev("UserPromptSubmit", T0 + 1.0, |_| {})
        });
        let rows = rows(&t, T0 + 2.0);
        let by = |id: &str| rows.iter().find(|r| r["id"] == id).unwrap().clone();
        assert_eq!(by(SID)["can_show"], true);
        assert!(by("aaaaaaa2").get("can_show").is_none());
    }

    #[test]
    fn the_real_focus_needs_recorded_creation_times() {
        struct Real;
        impl Focus for Real {
            fn available(&self) -> bool {
                true
            }
            fn foreground_pid(&self) -> Option<u32> {
                None
            }
            fn matches_process(&self, _: u32, _: &BTreeMap<String, u64>) -> bool {
                true
            }
            fn show(&self, _: &[u32], _: &BTreeMap<String, u64>) -> Result<(), ActionError> {
                Ok(())
            }
        }
        let mut t = Tracker::new(config(Path::new(".")), Arc::new(Real));
        t.apply(&ev("Stop", T0, |e| {
            e.pids = Some(vec![10]);
            e.pid_times = Some(BTreeMap::new());
        }));
        assert!(rows(&t, T0)[0].get("can_show").is_none());
        assert_eq!(t.show_target(SID), Err(ActionError::new("not supported")));
        t.apply(&ev("Stop", T0, |e| {
            e.pids = Some(vec![10]);
            e.pid_times = Some(BTreeMap::from([("10".to_string(), 7)]));
        }));
        assert_eq!(rows(&t, T0)[0]["can_show"], true);
        assert_eq!(t.show_target(SID).unwrap().1["10"], 7);
    }

    // ---- the usage alert ---------------------------------------------------------------
    #[test]
    fn the_usage_line_is_crossed_once_per_window() {
        let mut cfg = config(Path::new("."));
        cfg.flash_lights = vec!["desk".into()];
        cfg.usage_alert_pct = 90;
        let mut t = Tracker::new(cfg, Arc::new(NoFocus));
        let reading = |ts: f64, pct: f64, reset: f64| Event {
            ts,
            event: STATUS_EVENT.into(),
            rate_limits: Some(vec![(
                "five_hour".into(),
                Window {
                    pct,
                    resets_at: reset,
                },
            )]),
            ..Event::default()
        };
        t.apply(&reading(T0, 80.0, T0 + 3600.0));
        assert!(!t.take_usage_alert());
        t.apply(&reading(T0 + 1.0, 91.0, T0 + 3600.0));
        assert!(t.take_usage_alert());
        assert!(!t.take_usage_alert(), "once");
        t.apply(&reading(T0 + 2.0, 95.0, T0 + 3601.0));
        assert!(!t.take_usage_alert(), "same window");
        t.apply(&reading(T0 + 20000.0, 92.0, T0 + 20000.0 + 3600.0));
        assert!(t.take_usage_alert(), "a new window");
    }

    #[test]
    fn alternating_reset_times_do_not_alert_back_to_back() {
        let mut cfg = config(Path::new("."));
        cfg.usage_alert_pct = 90;
        let mut t = Tracker::new(cfg, Arc::new(NoFocus));
        let reading = |ts: f64, reset: f64| Event {
            ts,
            event: STATUS_EVENT.into(),
            rate_limits: Some(vec![(
                "five_hour".into(),
                Window {
                    pct: 95.0,
                    resets_at: reset,
                },
            )]),
            ..Event::default()
        };
        t.apply(&reading(T0, T0 + 3600.0));
        assert!(t.take_usage_alert());
        // a different reset time each second: A, B, A, B...
        for i in 1..20 {
            let reset = T0 + if i % 2 == 1 { 9000.0 } else { 3600.0 };
            t.apply(&reading(T0 + f64::from(i), reset));
            assert!(!t.take_usage_alert(), "second {i}");
        }
        t.apply(&reading(T0 + 21.0, T0 + 9000.0));
        assert!(t.take_usage_alert(), "after the gap it may come again");
    }

    // ---- kept between restarts -----------------------------------------------------------
    fn with_state(dir: &Path) -> ClaudeConfig {
        let mut cfg = config(&dir.join("spool"));
        cfg.state = Some(dir.join("claude-state.json"));
        cfg
    }

    #[test]
    fn a_restarted_companion_still_shows_a_waiting_session() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = with_state(dir.path());
        let mut t = Tracker::new(cfg.clone(), Arc::new(NoFocus));
        t.start().unwrap();
        emit(&cfg.spool, "UserPromptSubmit", T0, json!({}));
        emit(&cfg.spool, "Stop", T0 + 20.0, json!({}));
        emit(
            &cfg.spool,
            "Notification",
            T0 + 80.0,
            json!({"notification_type": "idle_prompt"}),
        );
        assert_eq!(
            t.update(T0 + 81.0).unwrap()["sessions"][0]["state"],
            "input"
        );
        // The companion restarts. Claude Code sends nothing while it waits for you...
        let mut again = Tracker::new(cfg, Arc::new(NoFocus));
        let data = again.update(T0 + 600.0).unwrap();
        // ...and the session is still there, as it was.
        assert_eq!(data["sessions"][0]["project"], "fire-api");
        assert_eq!(data["sessions"][0]["state"], "input");
    }

    #[test]
    fn pids_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = with_state(dir.path());
        let mut t = Tracker::new(cfg.clone(), FakeFocus::new());
        t.apply(&ev("PermissionRequest", T0, |e| {
            e.tool = Some("Bash".into());
            e.pids = Some(vec![10, 20]);
            e.pid_times = Some(BTreeMap::from([("10".to_string(), 99)]));
        }));
        t.update(T0 + 1.0);
        let mut again = Tracker::new(cfg, FakeFocus::new());
        again.start().unwrap();
        assert_eq!(
            again.show_target(SID).unwrap(),
            (vec![10, 20], BTreeMap::from([("10".to_string(), 99)]))
        );
    }

    #[test]
    fn the_state_file_is_the_python_companions_format() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = with_state(dir.path());
        let mut t = Tracker::new(cfg.clone(), Arc::new(NoFocus));
        t.apply(&ev("UserPromptSubmit", T0, |e| {
            e.project = Some("fire-api".into())
        }));
        t.apply(&Event {
            ts: T0,
            event: STATUS_EVENT.into(),
            rate_limits: Some(vec![(
                "five_hour".into(),
                Window {
                    pct: 5.0,
                    resets_at: T0 + 100.0,
                },
            )]),
            ..Event::default()
        });
        t.update(T0 + 1.0);
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(cfg.state.unwrap()).unwrap()).unwrap();
        assert_eq!(
            saved["sessions"][0],
            json!({"id": SID, "project": "fire-api", "state": "working", "detail": null, "since": T0,
                   "last": T0, "agent": null, "pids": null, "acked": null, "pid_times": null})
        );
        assert_eq!(
            saved["usage"]["five_hour"],
            json!({"pct": 5.0, "resets_at": T0 + 100.0})
        );
        assert_eq!(saved["usage_ts"], json!(T0));
        assert!(saved["usage_alerted_for"].is_null());
    }

    #[test]
    fn a_state_file_written_by_python_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = with_state(dir.path());
        fs::write(
            cfg.state.as_ref().unwrap(),
            r#"{"sessions": [{"id": "1e98f4c7", "project": "fire-api", "state": "input", "detail": null,
                "since": 1800000000.0, "last": 1800000050.0, "agent": null, "pids": [4, 8], "acked": null,
                "pid_times": {"4": 133, "8": 134}}],
               "usage": {"seven_day": {"pct": 9.0, "resets_at": 1800000900.0}}, "usage_ts": 1800000000.0,
               "model_usage": null, "model_ts": 0.0, "usage_alerted_for": 1799990000.0}"#,
        )
        .unwrap();
        let mut t = Tracker::new(cfg, FakeFocus::new());
        t.start().unwrap();
        assert_eq!(
            t.show_target(SID).unwrap().1,
            BTreeMap::from([("4".into(), 133), ("8".into(), 134)])
        );
        assert_eq!(t.usage_alerted_for, Some(1_799_990_000.0));
        assert_eq!(t.payload(T0 + 1.0)["usage"]["seven_day"]["pct"], 9);
    }

    #[test]
    fn saved_text_is_cleaned_and_clipped_like_a_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = with_state(dir.path());
        let long = "x".repeat(5000);
        let row = json!({
            "id": SID, "project": format!("a\u{1b}[31m\u{7}{long}"), "state": "input",
            "detail": format!("\u{0}\u{8}{long}"), "since": 1800000000.0, "last": 1800000050.0,
            "agent": "\u{1b}\u{7f}", "pids": null, "acked": null
        });
        fs::write(
            cfg.state.as_ref().unwrap(),
            json!({"sessions": [row]}).to_string(),
        )
        .unwrap();
        let mut t = Tracker::new(cfg, FakeFocus::new());
        t.start().unwrap();
        let s = t.sessions.get(SID).unwrap();
        let project = s.project.as_deref().unwrap();
        assert!(project.len() <= PROJECT_MAX_BYTES, "{project:?}");
        assert!(project.chars().all(|c| !c.is_control()), "{project:?}");
        assert!(project.starts_with('a'));
        let detail = s.detail.as_deref().unwrap();
        assert!(detail.len() <= TOOL_MAX_BYTES, "{detail:?}");
        assert!(detail.chars().all(|c| !c.is_control()), "{detail:?}");
        assert_eq!(s.agent, None, "nothing printable left");
    }

    #[test]
    fn a_damaged_state_file_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = with_state(dir.path());
        fs::write(
            cfg.state.as_ref().unwrap(),
            r#"{"sessions": [{"id": "../../x", "state": "input"}, 5], "usage": "x"}"#,
        )
        .unwrap();
        let mut t = Tracker::new(cfg, Arc::new(NoFocus));
        let data = t.update(T0).unwrap();
        assert!(data["sessions"].as_array().unwrap().is_empty() && !data.contains_key("usage"));
    }

    #[test]
    fn bad_entries_in_the_state_file_are_dropped_not_crashed_on() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = with_state(dir.path());
        let good = json!({"id": "1e98f4c7", "project": "fire-api", "state": "input", "detail": null,
                          "since": T0, "last": T0});
        let mut bad = good.clone();
        bad["id"] = "2e98f4c7".into();
        bad["project"] = 7.into(); // a number for a name
        fs::write(
            cfg.state.as_ref().unwrap(),
            json!({"sessions": [good, bad],
                   "usage": {"five_hour": {"pct": "42", "resets_at": T0 + 9.0},
                             "seven_day": {"pct": 9.0, "resets_at": T0 + 900.0}},
                   "usage_ts": T0,
                   "model_usage": {"pct": 1.0, "resets_at": T0 + 900.0}, "model_ts": T0})
            .to_string(),
        )
        .unwrap();
        let mut t = Tracker::new(cfg, Arc::new(NoFocus));
        let data = t.update(T0 + 1.0).unwrap();
        let projects: Vec<&Value> = data["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| &s["project"])
            .collect();
        assert_eq!(projects, [&json!("fire-api")]);
        assert_eq!(
            data["usage"],
            json!({"seven_day": {"pct": 9, "resets_in_s": 899, "lasts": true}, "age_s": 1})
        );
    }

    #[test]
    fn a_huge_or_linked_state_file_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = with_state(dir.path());
        let row = json!({"id": "1e98f4c7", "state": "input", "since": T0, "last": T0});
        let pad = " ".repeat(STATE_MAX_BYTES as usize);
        fs::write(
            cfg.state.as_ref().unwrap(),
            format!("{{\"sessions\":[{row}]}}{pad}"),
        )
        .unwrap();
        let mut t = Tracker::new(cfg, Arc::new(NoFocus));
        t.start().unwrap();
        assert!(t.sessions.is_empty());
    }

    #[test]
    fn a_state_file_with_too_many_sessions_keeps_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = with_state(dir.path());
        let rows: Vec<Value> = (0..MAX_TRACKED * 2)
            .map(|n| json!({"id": format!("{n:08x}"), "state": "input", "since": T0, "last": T0}))
            .collect();
        fs::write(
            cfg.state.as_ref().unwrap(),
            json!({"sessions": rows}).to_string(),
        )
        .unwrap();
        let mut t = Tracker::new(cfg, Arc::new(NoFocus));
        t.start().unwrap();
        assert_eq!(t.sessions.len(), MAX_TRACKED);
    }

    // ---- config ----------------------------------------------------------------------------
    fn cfg_of(text: &str) -> ClaudeConfig {
        let table: toml::Table = text.parse().unwrap();
        ClaudeConfig::from_config(&table, Path::new("/cfg"))
    }

    #[test]
    fn the_config_section_is_read_as_python_reads_it() {
        let off = cfg_of("");
        assert!(!off.enabled && off.state.is_none());
        assert!(
            !cfg_of("[claude]\nenabled = \"yes\"\n").enabled,
            "only true turns it on"
        );
        let on = cfg_of("[claude]\nenabled = true\n");
        assert!(on.enabled);
        assert_eq!(on.spool, Path::new("/cfg").join("claude-spool"));
        assert_eq!(on.state, Some(Path::new("/cfg").join("claude-state.json")));
        assert_eq!(
            (on.usage_alert_pct, on.done_delay_s),
            (0, 30.0),
            "no lights: no usage alert"
        );
        assert_eq!(
            on.flash_on,
            [State::Permission, State::Question, State::Input]
        );

        let full = cfg_of(
            "[claude]\nenabled = true\nflash_lights = \"desk\"\nflash_on = [\"input\", \"nonsense\", \"done\"]\n\
             done_delay_s = 99999\n",
        );
        assert_eq!(full.flash_lights, ["desk"]);
        assert_eq!(full.flash_on, [State::Input]);
        assert_eq!((full.usage_alert_pct, full.done_delay_s), (90, 3600.0));
        let some = cfg_of(
            "[claude]\nenabled = true\nflash_lights = [\"a\", \"\", 3, \"b\"]\nusage_alert_pct = 250\ndone_delay_s = -5\n",
        );
        assert_eq!(some.flash_lights, ["a", "b"]);
        assert_eq!((some.usage_alert_pct, some.done_delay_s), (100, 0.0));
        assert_eq!(
            cfg_of("[claude]\nenabled = true\ndone_delay_s = true\n").done_delay_s,
            30.0
        );
        let never =
            cfg_of("[claude]\nenabled = true\nflash_lights = [\"a\"]\nusage_alert_pct = 0\n");
        assert_eq!(never.usage_alert_pct, 0);
    }

    #[test]
    fn the_capability_is_advertised_only_when_enabled() {
        let on = Tracker::new(config(Path::new(".")), Arc::new(NoFocus));
        assert_eq!(on.capabilities(), ["claude"]);
        let mut cfg = config(Path::new("."));
        cfg.enabled = false;
        assert!(
            Tracker::new(cfg, Arc::new(NoFocus))
                .capabilities()
                .is_empty()
        );
    }

    type Seen = Vec<(Vec<(String, State)>, bool)>;

    #[test]
    fn the_feed_sends_the_payload_and_hands_alerts_on() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(dir.path());
        cfg.flash_lights = vec!["desk".into()];
        let claude = Arc::new(Claude::new(cfg, Arc::new(NoFocus)));
        let seen: Arc<Mutex<Seen>> = Arc::default();
        let sink: AlertSink = {
            let seen = seen.clone();
            Arc::new(move |a, u| seen.lock().unwrap().push((a.to_vec(), u)))
        };
        let mut feed = ClaudeFeed::new(claude, Some(sink));
        assert_eq!(feed.name(), "claude");
        assert_eq!(feed.capabilities(), ["claude"]);
        assert!(feed.policy().always);
        assert!(feed.read().unwrap().is_some());
        // a permission request written just now is applied and alerts at once
        let now = crate::claude::now_seconds();
        emit(
            dir.path(),
            "PermissionRequest",
            now,
            json!({"tool_name": "Bash"}),
        );
        let data = feed.read().unwrap().unwrap();
        assert_eq!(data["sessions"][0]["state"], "permission");
        feed.after();
        assert_eq!(
            seen.lock().unwrap()[0].0,
            [(SID.to_string(), State::Permission)]
        );
        assert!(feed.read().unwrap().is_none(), "nothing new");
        feed.begin(&Welcome {
            firmware: None,
            art_max: None,
        });
        assert!(
            feed.read().unwrap().is_some(),
            "a new connection hears it again"
        );
    }

    #[test]
    fn doctor_looks_at_the_spool_without_consuming_it() {
        let dir = tempfile::tempdir().unwrap();
        let t = tracker(dir.path());
        emit(dir.path(), "UserPromptSubmit", T0, json!({}));
        let got = t.doctor(T0 + 5.0);
        let get = |k: &str| got.iter().find(|(n, _)| *n == k).unwrap().1.clone();
        assert_eq!(
            (get("pending events").as_str(), get("sessions").as_str()),
            ("1", "1")
        );
        assert_eq!(get("last event"), "5 s ago");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "still there");
        let _ = Chain::default();
    }
}
