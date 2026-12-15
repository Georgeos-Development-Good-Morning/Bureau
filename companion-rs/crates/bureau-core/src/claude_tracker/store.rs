//! The state file (`claude-state.json`): sessions and usage kept between restarts.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::sessions::{Session, State};
use super::{MAX_TRACKED, STATE_MAX_BYTES, Tracker};
use crate::board_slots::{AGENT_DETAIL, AGENT_MODEL_LABEL, AGENT_NAME, AGENT_PROJECT};
use crate::claude::{PIDS_MAX, WINDOWS, Window, clip_text, number, refuse_link, session_id8};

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
        project: text("project", AGENT_PROJECT)?,
        state,
        detail: text("detail", AGENT_DETAIL)?,
        since: number(row.get("since")?)?,
        last: number(row.get("last")?)?,
        agent: text("agent", AGENT_NAME)?,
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

impl Tracker {
    // ---- kept between restarts -------------------------------------------------------
    // A Claude Code session waiting for you sends nothing, so one the companion forgot when it
    // restarted would stay off the board until its next prompt.
    pub(super) fn load_state(&mut self) {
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
            self.model_usage = Some((w, clip_text(label, AGENT_MODEL_LABEL)));
            self.model_ts = mts;
        }
        self.usage_alerted_for = raw.get("usage_alerted_for").and_then(number);
    }

    pub(super) fn save_state(&self) {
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
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::super::*;
    use super::*;
    use crate::claude::{Event, STATUS_EVENT};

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
    fn doctor_sees_what_the_running_companion_kept_after_it_emptied_the_spool() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = with_state(dir.path());
        let mut running = Tracker::new(cfg.clone(), Arc::new(NoFocus));
        running.start().unwrap();
        emit(&cfg.spool, "UserPromptSubmit", T0, json!({}));
        assert!(running.update(T0 + 1.0).is_some());
        assert_eq!(
            fs::read_dir(&cfg.spool).unwrap().count(),
            0,
            "spool emptied"
        );
        // `bureau doctor` runs in another process while the companion runs
        let doctor = Tracker::new(cfg.clone(), Arc::new(NoFocus));
        let got = doctor.doctor(T0 + 30.0);
        let get = |k: &str| got.iter().find(|(n, _)| *n == k).unwrap().1.clone();
        assert_eq!(get("pending events"), "0");
        assert_eq!(get("sessions"), "1");
        assert_eq!(get("last event"), "30 s ago");
        let saved = fs::read(cfg.state.as_ref().unwrap()).unwrap();
        let _ = doctor.doctor(T0 + 40.0);
        assert_eq!(
            fs::read(cfg.state.as_ref().unwrap()).unwrap(),
            saved,
            "doctor writes nothing"
        );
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
        assert!(project.len() <= AGENT_PROJECT, "{project:?}");
        assert!(project.chars().all(|c| !c.is_control()), "{project:?}");
        assert!(project.starts_with('a'));
        let detail = s.detail.as_deref().unwrap();
        assert!(detail.len() <= AGENT_DETAIL, "{detail:?}");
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
}
