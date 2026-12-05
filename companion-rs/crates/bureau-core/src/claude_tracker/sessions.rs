//! The session machine: what each agent session is doing (the table in the module's header),
//! which sessions the board is shown and in what order, whose terminal is in front, and the
//! alerts for sessions that start needing you. Knows nothing of plan usage or files.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value};

use super::{
    ALERT_FRESH_S, DEFAULT_AGENT, DONE_TTL_S, Focus, IDLE_MAX_AGE_S, MAX_ALERTS, MAX_SESSIONS,
    MAX_TRACKED, State, age,
};
use crate::actions::ActionError;
use crate::claude::{Event, MAX_AGE_S, is_session_id};

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Session {
    pub(super) id: String,
    pub(super) project: Option<String>,
    /// None: started, nothing to show yet.
    pub(super) state: Option<State>,
    pub(super) detail: Option<String>,
    /// When it entered `state`.
    pub(super) since: f64,
    /// Last event of any kind.
    pub(super) last: f64,
    /// Which AI tool ("omp"); None: Claude Code.
    pub(super) agent: Option<String>,
    /// The hook's parent processes, nearest first.
    pub(super) pids: Option<Vec<u32>>,
    /// The `since` of a state whose terminal was in front: no longer news.
    pub(super) acked: Option<f64>,
    /// Windows creation time of each usable pid.
    pub(super) pid_times: BTreeMap<String, u64>,
}

/// Every session tracked (at most `MAX_TRACKED`), and the alerts still to hand on.
#[derive(Debug, Default)]
pub(super) struct Sessions {
    map: HashMap<String, Session>,
    /// (session, state, when) that started needing you.
    alerts: Vec<(String, State, f64)>,
}

impl Sessions {
    pub(super) fn len(&self) -> usize {
        self.map.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub(super) fn get(&self, id: &str) -> Option<&Session> {
        self.map.get(id)
    }

    /// Every session, in no particular order.
    pub(super) fn iter(&self) -> impl Iterator<Item = &Session> {
        self.map.values()
    }

    /// A session read back from the state file: kept unless one with its id is already known
    /// or the table is full.
    pub(super) fn restore(&mut self, s: Session) {
        if self.map.len() < MAX_TRACKED {
            self.map.entry(s.id.clone()).or_insert(s);
        }
    }

    /// An event that only says the session is alive (the status line).
    pub(super) fn touch(&mut self, sid: Option<&str>, ts: f64) {
        if let Some(s) = sid.and_then(|id| self.map.get_mut(id)) {
            s.last = s.last.max(ts);
        }
    }

    /// A hook's event (anything but the status line). A state in `flash_on` that a session
    /// enters is queued as an alert.
    pub(super) fn apply(&mut self, ev: &Event, flash_on: &[State]) {
        let (ts, name) = (ev.ts, ev.event.as_str());
        let Some(sid) = ev.session.clone() else {
            return;
        };
        if name == "SessionEnd" {
            self.map.remove(&sid);
            return;
        }
        if !self.map.contains_key(&sid) {
            self.make_room();
            self.map.insert(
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
        let Some(s) = self.map.get_mut(&sid) else {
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
        while self.map.len() >= MAX_TRACKED {
            let victim = self
                .map
                .values()
                .min_by(|a, b| {
                    (a.state.is_some(), a.last)
                        .partial_cmp(&(b.state.is_some(), b.last))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|s| s.id.clone());
            match victim {
                Some(id) => self.map.remove(&id),
                None => break,
            };
        }
    }

    pub(super) fn expire(&mut self, now: f64) {
        self.map.retain(|_, s| {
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

    /// The `claude` message's `sessions`, per PROTOCOL.md.
    pub(super) fn rows(&self, now: f64, focus: &dyn Focus) -> Vec<Value> {
        let mut shown: Vec<(State, &Session)> = self
            .map
            .values()
            .filter(|s| s.state.is_some())
            .map(|s| (shown_state(s), s))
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
            if can_show(s, focus) {
                row.insert("can_show".into(), true.into()); // "Show on PC" can find its window
            }
            sessions.push(Value::Object(row));
        }
        sessions
    }

    // ---- the terminal window ------------------------------------------------------------
    /// A session whose terminal is in front has been seen: what it waits with is acknowledged
    /// (an alert still to come is dropped, a finished turn stops being news).
    pub(super) fn check_focus(&mut self, focus: &dyn Focus) {
        if !focus.available() {
            return;
        }
        let Some(fg) = focus.foreground_pid() else {
            return;
        };
        let seen: Vec<String> = self
            .map
            .values()
            .filter(|s| focused(s, Some(fg), focus))
            .map(|s| s.id.clone())
            .collect();
        for id in seen {
            if let Some(s) = self.map.get_mut(&id) {
                s.acked = Some(s.since);
            }
        }
    }

    /// What "Show on PC" needs for a session: its process ids and when they were created, from
    /// what its own hooks recorded. Errors: "unknown id" for a session this tracker doesn't
    /// know, "not supported" without a known terminal or off Windows.
    pub(super) fn show_target(
        &self,
        sid: &str,
        focus: &dyn Focus,
    ) -> Result<(Vec<u32>, BTreeMap<String, u64>), ActionError> {
        let s = is_session_id(sid)
            .then(|| self.map.get(sid))
            .flatten()
            .ok_or(ActionError::new("unknown id"))?;
        if !can_show(s, focus) {
            return Err(ActionError::new("not supported"));
        }
        Ok((s.pids.clone().unwrap_or_default(), s.pid_times.clone()))
    }

    // ---- alerts --------------------------------------------------------------------------
    /// The alerts due now (see `Tracker::take_alerts`); a finished turn waits `done_delay_s`.
    pub(super) fn take_alerts(
        &mut self,
        now: f64,
        focus: &dyn Focus,
        done_delay_s: f64,
    ) -> Vec<(String, State)> {
        let fg = if focus.available() {
            focus.foreground_pid()
        } else {
            None
        };
        let (mut ready, mut waiting) = (Vec::new(), Vec::new());
        for (sid, state, ts) in std::mem::take(&mut self.alerts) {
            let Some(s) = self.map.get(&sid) else {
                continue; // gone
            };
            if s.state != Some(state) || s.since != ts {
                continue; // answered, or on to something else
            }
            if s.acked == Some(ts) || focused(s, fg, focus) {
                continue;
            }
            let delay = if state.waiting() { 0.0 } else { done_delay_s };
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
}

fn focused(s: &Session, fg: Option<u32>, focus: &dyn Focus) -> bool {
    match (fg, &s.pids) {
        (Some(fg), Some(pids)) => pids.contains(&fg) && focus.matches_process(fg, &s.pid_times),
        _ => false,
    }
}

fn can_show(s: &Session, focus: &dyn Focus) -> bool {
    s.pids.as_ref().is_some_and(|p| !p.is_empty())
        && focus.available()
        && (!focus.needs_times() || !s.pid_times.is_empty())
}

/// What the board is told: a finished turn (`input`) whose terminal was in front is `done`,
/// so the Home tile and Standby stop calling for you. Permission requests and questions stay
/// until they are answered.
fn shown_state(s: &Session) -> State {
    let state = s.state.unwrap_or(State::Done);
    if state == State::Input && s.acked == Some(s.since) {
        State::Done
    } else {
        state
    }
}
