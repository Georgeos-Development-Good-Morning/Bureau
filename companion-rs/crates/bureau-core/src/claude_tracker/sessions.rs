//! Agent sessions: what each one is doing, read from the hook spool, and which needs you.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;

use super::{
    ALERT_FRESH_S, DONE_TTL_S, FUTURE_SLACK_S, IDLE_MAX_AGE_S, MAX_ALERTS, MAX_PER_TICK,
    MAX_SPOOL_FILES, MAX_TRACKED, PRUNE_EVERY_S, SILENT_MAX_AGE_S, Tracker,
};
use crate::actions::ActionError;
use crate::claude::{
    Event, MAX_AGE_S, MAX_FILE_BYTES, MAX_SPOOL_SCAN, STATUS_EVENT, is_link, is_session_id,
    parse_event, prune, refuse_link,
};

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

    pub(crate) fn parse(text: &str) -> Option<Self> {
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
    pub(super) fn rank(self) -> u8 {
        self as u8
    }

    /// Someone has to answer.
    fn waiting(self) -> bool {
        matches!(self, Self::Permission | Self::Question)
    }

    /// Nothing happens until you come back: an answer, or the next prompt.
    fn waits_for_you(self) -> bool {
        self.waiting() || self == Self::Input
    }
}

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
    /// The agent's own process (id, creation time), once two events have told it apart.
    pub(super) owner: Option<(u32, u64)>,
}

/// The nearest process two chains of hook parents share, with its creation time. Each hook may
/// run in a shell of its own that ends with it; what the hooks of one session have in common
/// first is the agent.
fn shared_parent(
    pids: &[u32],
    times: &BTreeMap<String, u64>,
    before: &BTreeMap<String, u64>,
) -> Option<(u32, u64)> {
    pids.iter().find_map(|pid| {
        let key = pid.to_string();
        let created = *times.get(&key)?;
        (before.get(&key) == Some(&created)).then_some((*pid, created))
    })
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

impl Tracker {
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
            if let Some(limits) = &ev.rate_limits
                && ts >= self.usage_ts
            {
                self.take_usage(limits.clone(), ts);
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
                    owner: None,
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
            let times = ev.pid_times.clone().unwrap_or_default();
            // None for a session resumed in another terminal, until its next event.
            s.owner = shared_parent(pids, &times, &s.pid_times);
            s.pids = Some(pids.clone());
            s.pid_times = times;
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
        let focus = self.focus.clone();
        self.sessions.retain(|_, s| {
            // A session waiting for you can sit untouched for hours (Claude Code sends nothing
            // meanwhile); anything else that falls silent that long has ended without saying so.
            let max_age = if s.state.is_some_and(State::waits_for_you) {
                // ...unless its agent crashed or was closed: nobody is left to answer.
                if s.owner.is_some_and(|(pid, at)| focus.ended(pid, at)) {
                    return false;
                }
                IDLE_MAX_AGE_S
            } else {
                SILENT_MAX_AGE_S
            };
            !(now - s.last > max_age
                || (s.state == Some(State::Done) && now - s.since > DONE_TTL_S))
        });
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

    pub(super) fn can_show(&self, s: &Session) -> bool {
        s.pids.as_ref().is_some_and(|p| !p.is_empty())
            && self.focus.available()
            && (!self.focus.needs_times() || !s.pid_times.is_empty())
    }

    /// A session whose terminal is in front has been seen: what it waits with is acknowledged
    /// (an alert still to come is dropped, a finished turn stops being news).
    pub(super) fn check_focus(&mut self) {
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
    pub(super) fn shown_state(&self, s: &Session) -> State {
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

    /// `(session, state)` for each session that started needing you (a state in `flash_on`) in
    /// the last `ALERT_FRESH_S`, since the last call. A permission request or a question is here
    /// at once; a finished turn (`input`) after `done_delay_s`, and only if the session is still
    /// in that state. Not here: a session whose terminal is in front (you are looking at it), a
    /// state sent again or restored after a restart (isn't new), one replayed from the spool
    /// after the companion was down (a question answered long ago).
    pub(super) fn take_alerts(&mut self, now: f64) -> Vec<(String, State)> {
        if self.alerts.is_empty() {
            return Vec::new(); // asks no window which is in front
        }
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
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::super::*;
    use super::*;
    use crate::claude::{hook_event, write_event};

    #[test]
    fn a_waiting_session_goes_once_its_own_process_has_ended() {
        let focus = FakeFocus::new();
        let mut t = with_focus(focus.clone(), 0.0);
        let chain = |pids: [u32; 3]| {
            move |e: &mut Event| {
                e.pids = Some(pids.to_vec());
                e.pid_times = Some(
                    pids.iter()
                        .map(|p| (p.to_string(), u64::from(*p)))
                        .collect(),
                );
            }
        };
        // 7: the agent, 9: its terminal, 100 and 101: the shells the hooks ran in.
        t.apply(&ev("UserPromptSubmit", T0, chain([100, 7, 9])));
        t.apply(&ev("PermissionRequest", T0 + 1.0, chain([101, 7, 9])));
        focus.ended.lock().unwrap().extend([100, 101]);
        t.expire(T0 + 3600.0);
        assert_eq!(rows(&t, T0 + 3600.0).len(), 1, "a hook's shell always ends");
        focus.ended.lock().unwrap().push(7);
        t.expire(T0 + 3601.0);
        assert!(rows(&t, T0 + 3601.0).is_empty());
    }

    #[test]
    fn a_waiting_session_whose_process_is_not_known_stays() {
        let focus = FakeFocus::new();
        focus.ended.lock().unwrap().extend([7, 9]);
        let mut t = with_focus(focus, 0.0);
        // One event alone doesn't tell the agent from a hook's shell...
        t.apply(&ev("PermissionRequest", T0, |e| {
            e.pids = Some(vec![7, 9]);
            e.pid_times = Some([("7".into(), 1), ("9".into(), 1)].into());
        }));
        t.expire(T0 + 60.0);
        assert_eq!(rows(&t, T0 + 60.0).len(), 1);
        // ...and an id that another process has now is not the same parent.
        t.apply(&ev("PermissionRequest", T0 + 61.0, |e| {
            e.pids = Some(vec![7, 9]);
            e.pid_times = Some([("7".into(), 2), ("9".into(), 2)].into());
        }));
        t.expire(T0 + 62.0);
        assert_eq!(rows(&t, T0 + 62.0).len(), 1);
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
    fn done_decays_and_idle_sessions_expire() {
        let mut t = tracker(Path::new("."));
        t.apply(&ev("Stop", T0, |_| {}));
        t.expire(T0 + DONE_TTL_S - 1.0);
        assert_eq!(t.sessions.len(), 1);
        t.expire(T0 + DONE_TTL_S + 1.0);
        assert!(t.sessions.is_empty());
        t.apply(&ev("UserPromptSubmit", T0, |_| {}));
        t.expire(T0 + SILENT_MAX_AGE_S + 1.0);
        assert!(t.sessions.is_empty());
    }

    #[test]
    fn a_session_waiting_for_you_outlives_the_silent_session_cut_off() {
        let mut t = tracker(Path::new("."));
        t.apply(&ev("UserPromptSubmit", T0, |_| {}));
        t.apply(&ev("Notification", T0 + 60.0, |e| {
            e.notification_type = Some("idle_prompt".into())
        }));
        let late = T0 + 60.0 + SILENT_MAX_AGE_S + 1.0;
        t.expire(late);
        assert_eq!(rows(&t, late)[0]["state"], "input");
        t.expire(T0 + 60.0 + IDLE_MAX_AGE_S + 1.0);
        assert!(t.sessions.is_empty());
    }

    /// Claude Code says nothing while it waits for an answer, and you may be away for hours.
    #[test]
    fn a_question_or_a_permission_request_waits_as_long_as_a_finished_turn() {
        for (tool, state) in [("Bash", "permission"), ("AskUserQuestion", "question")] {
            let mut t = tracker(Path::new("."));
            t.apply(&ev("PermissionRequest", T0, |e| e.tool = Some(tool.into())));
            let late = T0 + IDLE_MAX_AGE_S - 1.0;
            t.expire(late);
            assert_eq!(rows(&t, late)[0]["state"], state);
            t.expire(T0 + IDLE_MAX_AGE_S + 1.0);
            assert!(t.sessions.is_empty(), "{state}");
        }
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
        for (name, ts) in [("4-old", T0 - MAX_AGE_S - 60.0), ("5-future", T0 + 3600.0)] {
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
            ended: Mutex::default(),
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
}
