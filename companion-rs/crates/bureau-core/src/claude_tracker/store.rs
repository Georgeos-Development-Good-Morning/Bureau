//! The tracker's files: the spool folder the hooks drop events in, and `claude-state.json`, the
//! sessions and usage kept between restarts (the Python companion's file, in its format). Every
//! file is distrusted: links refused, sizes capped, each field checked again.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;

use serde_json::{Value, json};

use super::sessions::{Session, Sessions};
use super::usage::PlanUsage;
use super::{
    FUTURE_SLACK_S, MAX_PER_TICK, MAX_SPOOL_FILES, MAX_TRACKED, PRUNE_EVERY_S, STATE_MAX_BYTES,
    State,
};
use crate::board_slots::{AGENT_DETAIL, AGENT_MODEL_LABEL, AGENT_NAME, AGENT_PROJECT};
use crate::claude::{
    Event, MAX_AGE_S, MAX_FILE_BYTES, MAX_SPOOL_SCAN, PIDS_MAX, WINDOWS, Window, clip_text,
    is_link, number, parse_event, prune, refuse_link, session_id8,
};

// ---- spool -------------------------------------------------------------------------------

/// Reads (and, with `delete`, deletes) up to `MAX_PER_TICK` spool files, oldest first, and
/// returns their events in timestamp order. Ignored: files that are too big, malformed, from the
/// future or too old. `last_prune` is when stale files were last cleared (once a minute).
pub(super) fn read_spool(spool: &Path, now: f64, delete: bool, last_prune: &mut f64) -> Vec<Event> {
    if refuse_link(spool).is_err() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(spool) else {
        return Vec::new();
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
    if delete && now - *last_prune >= PRUNE_EVERY_S {
        *last_prune = now;
        prune(spool, now, MAX_AGE_S, true); // .json files are all read (and aged) below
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
    events.into_iter().map(|(_, _, ev)| ev).collect()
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

// ---- kept between restarts -------------------------------------------------------------
// A Claude Code session waiting for you sends nothing, so one the companion forgot when it
// restarted would stay off the board until its next prompt.

/// Adds what the state file at `path` holds to `sessions` and `usage`: sessions not already
/// known, and readings newer than the ones known. A file that is missing, a link, too big or
/// not JSON changes nothing.
pub(super) fn load_state(path: &Path, sessions: &mut Sessions, usage: &mut PlanUsage) {
    if !path.is_file() || refuse_link(path).is_err() {
        return;
    }
    let Some(text) = crate::text::read_capped(path, STATE_MAX_BYTES) else {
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
            if let Some(s) = session_from_state(row) {
                sessions.restore(s);
            }
        }
    }
    let ts = raw.get("usage_ts").and_then(number);
    if let (Some(saved), Some(ts)) = (raw.get("usage").and_then(Value::as_object), ts)
        && ts > usage.plan_ts
    {
        let kept: Vec<(String, Window)> = WINDOWS
            .iter()
            .filter_map(|k| Some((k.to_string(), window_ok(saved.get(*k)?)?)))
            .collect();
        if !kept.is_empty() {
            usage.plan = kept;
            usage.plan_ts = ts;
        }
    }
    let mts = raw.get("model_ts").and_then(number);
    if let (Some(model), Some(mts)) = (raw.get("model_usage"), mts)
        && mts > usage.model_ts
        && let Some(w) = window_ok(model)
        && let Some(label) = model.get("label").and_then(Value::as_str)
    {
        usage.model = Some((w, clip_text(label, AGENT_MODEL_LABEL)));
        usage.model_ts = mts;
    }
    usage.alerted_for = raw.get("usage_alerted_for").and_then(number);
}

/// Writes `sessions` and `usage` to the state file at `path` (atomically; never through a link).
pub(super) fn save_state(path: &Path, sessions: &Sessions, usage: &PlanUsage) {
    let mut rows: Vec<&Session> = sessions.iter().collect();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    let plan: Value = if usage.plan.is_empty() {
        Value::Null
    } else {
        Value::Object(
            usage
                .plan
                .iter()
                .map(|(k, w)| (k.clone(), window_value(w)))
                .collect(),
        )
    };
    let model = usage
        .model
        .as_ref()
        .map(|(w, label)| json!({"pct": w.pct, "resets_at": w.resets_at, "label": label}));
    let data = json!({
        "sessions": rows.into_iter().map(session_to_state).collect::<Vec<_>>(),
        "usage": plan, "usage_ts": usage.plan_ts,
        "model_usage": model, "model_ts": usage.model_ts,
        "usage_alerted_for": usage.alerted_for,
    });
    let result =
        refuse_link(path).and_then(|()| crate::atomic::write(path, data.to_string().as_bytes()));
    if let Err(e) = result {
        tracing::debug!("couldn't save the claude state: {:?}", e.kind());
    }
}

fn window_ok(w: &Value) -> Option<Window> {
    let w = w.as_object()?;
    Some(Window {
        pct: number(w.get("pct")?)?,
        resets_at: number(w.get("resets_at")?)?,
    })
}

fn window_value(w: &Window) -> Value {
    json!({"pct": w.pct, "resets_at": w.resets_at})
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
