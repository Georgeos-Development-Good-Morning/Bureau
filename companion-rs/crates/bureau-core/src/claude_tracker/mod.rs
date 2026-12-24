//! What each AI agent session is doing, and Claude's plan usage.
//! The hooks (`claude.rs`) drop small files in a spool folder; this drains it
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
//! minutes are dropped (a session waiting for you, 8 hours, or once its process is known to have
//! ended: a crash says no `SessionEnd`). Spool files are distrusted: bigger
//! than 4 KB, malformed, from the future or older than 8 hours (`claude::MAX_AGE_S`: the events
//! are applied in order up to that age and the rule above decides what is left), they are
//! ignored, and every file is deleted once read.
//!
//! The spool is read (`Tracker::poll`) for the companion's whole life, by the Runtime, signed in
//! or not, so what happened while the board was away is known when it is back; each poll hands
//! back its `Alerts` (what the lights flash for, board or no board), and the feed only reports
//! (`Tracker::report`). The sessions are also kept in `claude-state.json` (the Python
//! companion's file, in its format) so a restart doesn't forget a session that is waiting.
//!
//! Unlike Python this keeps at most `MAX_TRACKED` sessions (a flood of made-up session ids from
//! the spool can't make the companion grow without bound) and reads the state file at most
//! `STATE_MAX_BYTES` deep.
//!
//! Here: the public surface (`Tracker`, its config, `Focus`, `Claude`, `ClaudeFeed`) and what the
//! board is sent. The sessions (spool, state machine, alerts, the terminal in front) are in
//! `sessions`, the plan usage's pace and forecast in `usage`, the state file in `store`.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::actions::ActionError;
use crate::claude::{WINDOWS, Window, refuse_link, spool_dir};
use crate::feed::{Again, Feed, Payload, Policy, Reading, Round};
use crate::protocol::Welcome;

/// Rows on the board.
pub const MAX_SESSIONS: usize = 4;
/// Spool files read per drain.
pub const MAX_PER_TICK: usize = 200;
/// Beyond this, the oldest are deleted unread.
pub const MAX_SPOOL_FILES: usize = 2000;
pub const DONE_TTL_S: f64 = 10.0 * 60.0;
/// A session waiting for you stays this long without an event. It is also how old an event may be
/// and still be applied (`claude::MAX_AGE_S`, the one age rule): the events are applied in order
/// and `expire` then decides per state, so a question asked early in a long gap is still there and
/// a permission answered inside it is not.
pub const IDLE_MAX_AGE_S: f64 = crate::claude::MAX_AGE_S;
/// Anything else (working, done, ...) that falls silent this long has ended without saying so.
pub const SILENT_MAX_AGE_S: f64 = 30.0 * 60.0;
/// A light alert for a wait older than this (replayed) is skipped.
pub const ALERT_FRESH_S: f64 = 60.0;
pub const RESEND_S: f64 = 60.0;
/// How often the Runtime has the spool read.
pub const POLL_EVERY: Duration = Duration::from_secs(1);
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

mod sessions;
mod store;
pub mod t3;
#[cfg(test)]
mod test_support;
pub mod tokens;
mod usage;

pub use sessions::State;
pub use usage::{Forecast, forecast};

use sessions::Session;

/// What one `poll` found worth a flash, each once: the sessions that started needing you
/// (`(session, state)`) and whether the current session's usage reached `usage_alert_pct`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Alerts {
    pub sessions: Vec<(String, State)>,
    pub usage: bool,
}

impl Alerts {
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty() && !self.usage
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
    /// Has the process with this id and creation time certainly ended? False when it can't be
    /// told.
    fn ended(&self, _pid: u32, _created: u64) -> bool {
        false
    }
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
    /// T3 Code's provider logs, read for plan usage when no status line draws (`t3`); None: off.
    pub t3_logs: Option<PathBuf>,
    /// Claude Code's transcripts, read for the token totals (`tokens`); None: off.
    pub transcripts: Option<PathBuf>,
}

impl ClaudeConfig {
    pub const DEFAULT_DONE_DELAY_S: f64 = crate::config::claude::DEFAULT_DONE_DELAY_S;

    pub fn new(spool: PathBuf) -> Self {
        Self {
            enabled: true,
            spool,
            state: None,
            flash_lights: Vec::new(),
            flash_on: vec![State::Permission, State::Question, State::Input],
            usage_alert_pct: 0,
            done_delay_s: Self::DEFAULT_DONE_DELAY_S,
            t3_logs: None,
            transcripts: None,
        }
    }

    /// The `[claude]` of config.toml (`config::claude` reads it, and has the notes), with the
    /// folders it stands for. `dir` is the config folder.
    pub fn from_config(config: &crate::config::Config, dir: &Path) -> Self {
        let section = config.claude(&mut Vec::new());
        let mut cfg = Self::new(spool_dir(dir));
        if !section.enabled {
            cfg.enabled = false;
            return cfg;
        }
        cfg.state = Some(dir.join("claude-state.json"));
        cfg.flash_lights = section.flash_lights;
        cfg.flash_on = section.flash_on;
        cfg.usage_alert_pct = section.usage_alert_pct;
        cfg.done_delay_s = section.done_delay_s;
        if section.token_stats {
            cfg.transcripts = tokens::default_root();
        }
        if section.usage_from_t3 {
            cfg.t3_logs = match section.t3_logs {
                Some(folder) => Some(PathBuf::from(folder)),
                None => crate::paths::home_dir().map(|h| t3::default_dir(&h)),
            };
        }
        cfg
    }
}

pub struct Tracker {
    config: ClaudeConfig,
    focus: Arc<dyn Focus>,
    sessions: HashMap<String, Session>,
    /// The plan-wide windows.
    usage: Vec<(String, Window)>,
    usage_ts: f64,
    last_event: Option<f64>,
    /// When T3 Code's logs were last looked at, and the time of the newest reading found there.
    last_t3_read: f64,
    t3_reading: Option<f64>,
    /// Token totals from Claude Code's transcripts; None: off.
    tokens: Option<tokens::TokenStats>,
    started: bool,
    last_sig: Option<String>,
    /// The signature of what the state file has.
    saved_sig: Option<String>,
    last_sent: f64,
    last_prune: f64,
    /// (session, state, when) that started needing you.
    alerts: Vec<(String, State, f64)>,
    /// The reading time of an alert not yet taken.
    usage_alert: Option<f64>,
    usage_alerted_for: Option<f64>,
    /// When (reading time) the last usage alert was raised; not kept between restarts.
    usage_alert_ts: Option<f64>,
    hist: HashMap<String, Vec<(f64, f64, f64)>>,
}

impl Tracker {
    pub fn new(config: ClaudeConfig, focus: Arc<dyn Focus>) -> Self {
        Self {
            tokens: config.transcripts.clone().map(tokens::TokenStats::new),
            config,
            focus,
            sessions: HashMap::new(),
            usage: Vec::new(),
            usage_ts: 0.0,
            last_event: None,
            last_t3_read: f64::NEG_INFINITY,
            t3_reading: None,
            started: false,
            last_sig: None,
            saved_sig: None,
            last_sent: 0.0,
            last_prune: f64::NEG_INFINITY,
            alerts: Vec::new(),
            usage_alert: None,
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
        if !usage.is_empty() {
            usage.insert("age_s".into(), age(now - self.usage_ts).into());
            data.insert("usage".into(), Value::Object(usage));
        }
        if let Some(tokens) = self.tokens.as_ref().and_then(|t| t.snapshot(now)) {
            data.insert("tokens".into(), tokens);
        }
        data.insert("sessions".into(), Value::Array(sessions));
        data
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
        json!([usage, rows, data.get("tokens")]).to_string()
    }

    /// Blocking (local files). Reads what happened since the last call: the spool, T3 Code's
    /// logs, the token totals; lets the sessions that have ended go; keeps the state file; and
    /// hands back the alerts that came of it, each once. Called by the Runtime every `POLL_EVERY`
    /// for the companion's whole life, whoever is signed in.
    pub fn poll(&mut self, now: f64) -> Alerts {
        if !self.started
            && let Err(e) = self.start()
        {
            tracing::debug!("claude spool: {:?}", e.kind());
        }
        self.drain(now, true);
        self.read_t3(now);
        if let Some(tokens) = &mut self.tokens {
            tokens.update(now);
        }
        self.expire(now);
        self.check_focus();
        let sig = Self::signature(&self.payload(now));
        if self.saved_sig.as_deref() != Some(sig.as_str()) {
            self.saved_sig = Some(sig);
            self.save_state(); // something changed: a restart picks up from here
        }
        Alerts {
            sessions: self.take_alerts(now),
            usage: self.take_usage_alert(now),
        }
    }

    /// The payload to send now, or None when nothing changed and the last one went out less than
    /// a minute ago. Reads nothing: what `poll` has learned.
    pub fn report(&mut self, now: f64) -> Option<Payload> {
        let data = self.payload(now);
        let sig = Self::signature(&data);
        if self.last_sig.as_deref() == Some(sig.as_str()) && now - self.last_sent < RESEND_S {
            return None;
        }
        self.last_sig = Some(sig);
        self.last_sent = now;
        Some(data)
    }

    /// `poll`, then `report` (what a test, or a caller with no one else polling, wants); the
    /// alerts are dropped.
    pub fn update(&mut self, now: f64) -> Option<Payload> {
        self.poll(now);
        self.report(now)
    }

    /// A reading of the plan's windows (status line or T3 Code), taken as the current usage.
    fn take_usage(&mut self, plan: Vec<(String, Window)>, ts: f64) {
        if plan.is_empty() {
            return;
        }
        self.check_usage_alert(&plan, ts);
        self.note_history(&plan, ts);
        self.usage = plan;
        self.usage_ts = ts;
    }

    /// Blocking (local files). Every `t3::READ_EVERY_S`, T3 Code's newest usage reading, if it
    /// is newer than what the tracker has (a status line may have said more lately) and not
    /// from the future.
    fn read_t3(&mut self, now: f64) {
        let Some(dir) = self.config.t3_logs.clone() else {
            return;
        };
        if now - self.last_t3_read < t3::READ_EVERY_S {
            return;
        }
        self.last_t3_read = now;
        let Some((ts, plan)) = t3::latest_usage(&dir) else {
            return;
        };
        if ts > now + FUTURE_SLACK_S {
            return;
        }
        self.t3_reading = Some(self.t3_reading.unwrap_or(ts).max(ts));
        if ts > self.usage_ts {
            self.take_usage(plan, ts);
        }
    }

    /// A new connection: the next `update` sends whatever the state is.
    pub fn resend(&mut self) {
        self.last_sig = None;
    }

    /// For `bureau doctor`: how the spool looks, without consuming it. A running companion
    /// empties the spool within a second and keeps what it learned in the state file, so the
    /// peek starts from that file (read only: nothing here saves) and adds what is still pending.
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
        peek.load_state();
        peek.drain(now, false);
        peek.read_t3(now);
        peek.expire(now);
        // The state file keeps no event time of its own: its newest session's is the last one.
        let kept = peek.sessions.values().map(|s| s.last).reduce(f64::max);
        peek.last_event = match (peek.last_event, kept) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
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
            peek.last_event.map_or(
                "none in the last 8 hours, and no session waiting for you".to_string(),
                |t| format!("{} s ago", (now - t).max(0.0) as i64),
            ),
        ));
        let data = peek.payload(now);
        out.push((
            "sessions",
            data["sessions"].as_array().map_or(0, Vec::len).to_string(),
        ));
        out.push(("usage known", data.contains_key("usage").to_string()));
        out.push((
            "usage from T3 Code",
            match (&self.config.t3_logs, peek.t3_reading) {
                (None, _) => "off".to_string(),
                (Some(_), Some(t)) => format!("read {} s ago", (now - t).max(0.0) as i64),
                (Some(dir), None) => format!("no reading in {}", dir.display()),
            },
        ));
        // Not read here: the first read takes seconds.
        out.push((
            "token totals",
            match &self.config.transcripts {
                None => "off".to_string(),
                Some(dir) if dir.is_dir() => format!("on, from {}", dir.display()),
                Some(dir) => format!("no transcripts in {}", dir.display()),
            },
        ));
        out
    }
}

fn age(seconds: f64) -> i64 {
    (seconds as i64).max(0)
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

    /// Reads what happened since the last call (`Tracker::poll`), at the time it is, and hands
    /// back its alerts.
    pub fn poll(&self) -> Alerts {
        self.lock().poll(crate::claude::now_seconds())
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

/// Agent sessions and usage. Every second; the tracker returns nothing when there is nothing new.
/// It reads nothing itself: `Claude::poll` (the Runtime's upkeep) does, and the alerts go with it.
pub struct ClaudeFeed {
    claude: Arc<Claude>,
}

impl ClaudeFeed {
    pub fn new(claude: Arc<Claude>) -> Self {
        Self { claude }
    }
}

impl Feed for ClaudeFeed {
    fn name(&self) -> &'static str {
        "claude"
    }

    fn label(&self) -> &'static str {
        "Claude"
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

    fn round(&mut self, round: &Round) -> Result<Reading, String> {
        let mut claude = self.claude.lock();
        if round.again != Again::No {
            claude.resend();
        }
        Ok(Reading::of(claude.report(crate::claude::now_seconds())))
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::claude::Event;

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

    /// `forgot`: the sessions go again, and nothing is news: no alert comes of it.
    #[test]
    fn a_resend_sends_the_sessions_again_without_a_second_alert() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = tracker(dir.path());
        emit(
            dir.path(),
            "PermissionRequest",
            T0,
            json!({"tool_name": "Bash"}),
        );
        assert_eq!(
            t.poll(T0 + 1.0).sessions.len(),
            1,
            "the lights are told once"
        );
        let first = t.report(T0 + 1.0).unwrap();
        assert_eq!(first["sessions"][0]["state"], "permission");
        assert!(t.poll(T0 + 2.0).is_empty());
        assert!(t.report(T0 + 2.0).is_none());
        t.resend();
        assert!(t.poll(T0 + 3.0).is_empty(), "no second alert");
        let again = t.report(T0 + 3.0).unwrap();
        assert_eq!(again["sessions"][0]["state"], "permission");
    }

    /// The companion was away from the board for 40 minutes (nobody signed in to read the spool
    /// meanwhile): one permission was answered inside the gap, a question was not.
    #[test]
    fn a_long_gap_shows_what_still_waits_and_not_what_was_answered() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = tracker(dir.path());
        let gap = 40.0 * 60.0;
        emit_for(
            dir.path(),
            "PermissionRequest",
            "aaaaaaa1",
            T0,
            json!({"tool_name": "Bash"}),
        );
        emit_for(dir.path(), "PostToolUse", "aaaaaaa1", T0 + 300.0, json!({}));
        emit_for(
            dir.path(),
            "PermissionRequest",
            "bbbbbbb2",
            T0 + 60.0,
            json!({"tool_name": "AskUserQuestion"}),
        );
        let alerts = t.poll(T0 + gap);
        let data = t.report(T0 + gap).unwrap();
        let rows = data["sessions"].as_array().unwrap();
        assert_eq!(
            rows.len(),
            1,
            "the answered one has been quiet for 35 minutes"
        );
        assert_eq!(rows[0]["id"], "bbbbbbb2");
        assert_eq!(rows[0]["state"], "question");
        assert!(alerts.is_empty(), "an old wait is not a flash");
    }

    /// The feed's `report` reads nothing: someone else (`poll`, the Runtime's) does.
    #[test]
    fn report_reads_nothing_and_poll_reads_for_whoever_asks() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = tracker(dir.path());
        t.poll(T0);
        emit(dir.path(), "UserPromptSubmit", T0 + 1.0, json!({}));
        let first = t.report(T0 + 2.0).unwrap();
        assert_eq!(first["sessions"], json!([]), "not read yet");
        assert!(
            fs::read_dir(dir.path())
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".json")),
            "still in the spool"
        );
        t.poll(T0 + 3.0);
        assert_eq!(
            t.report(T0 + 3.0).unwrap()["sessions"][0]["state"],
            "working"
        );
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
            ended: Mutex::default(),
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

    fn cfg_of(text: &str) -> ClaudeConfig {
        ClaudeConfig::from_config(&crate::config::parse(text).unwrap(), Path::new("/cfg"))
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

    /// The upkeep's poll hands the alerts back, whether or not a feed runs; the feed only reports.
    #[test]
    fn the_poll_hands_back_alerts_and_the_feed_sends_the_payload() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(dir.path());
        cfg.flash_lights = vec!["desk".into()];
        let claude = Arc::new(Claude::new(cfg, Arc::new(NoFocus)));
        let mut feed = ClaudeFeed::new(claude.clone());
        assert_eq!(feed.name(), "claude");
        assert_eq!(feed.capabilities(), ["claude"]);
        assert!(feed.policy().always);
        assert!(
            feed.round(&crate::feed::Round::default())
                .map(|r| r.message)
                .unwrap()
                .is_some()
        );
        // a permission request written just now is applied and alerts at once
        let now = crate::claude::now_seconds();
        emit(
            dir.path(),
            "PermissionRequest",
            now,
            json!({"tool_name": "Bash"}),
        );
        let alerts = claude.poll(); // the Runtime's upkeep
        assert_eq!(alerts.sessions, [(SID.to_string(), State::Permission)]);
        assert!(!alerts.usage);
        assert!(claude.poll().is_empty(), "once");
        let data = feed
            .round(&crate::feed::Round::default())
            .map(|r| r.message)
            .unwrap()
            .unwrap();
        assert_eq!(data["sessions"][0]["state"], "permission");
        assert!(
            feed.round(&crate::feed::Round::default())
                .map(|r| r.message)
                .unwrap()
                .is_none(),
            "nothing new"
        );
        feed.begin(&Welcome {
            firmware: None,
            art_max: None,
            screen_on: true,
            trial: None,
        });
        assert!(
            feed.round(&crate::feed::Round::default())
                .map(|r| r.message)
                .unwrap()
                .is_some(),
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
    }
}
