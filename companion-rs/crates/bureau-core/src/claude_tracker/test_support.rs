//! What the tracker's tests share.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::{ClaudeConfig, Focus, NoFocus, Tracker};
use crate::actions::ActionError;
use crate::claude::{Event, hook_event, write_event};

pub(super) const T0: f64 = 1_800_000_000.0;

pub(super) const SID: &str = "1e98f4c7";

pub(super) struct FakeFocus {
    pub(super) front: Mutex<Option<u32>>,
    pub(super) can: bool,
    pub(super) ended: Mutex<Vec<u32>>,
    pub(super) shown: Mutex<Vec<Vec<u32>>>,
    pub(super) result: Result<(), ActionError>,
}

impl FakeFocus {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            front: Mutex::new(None),
            can: true,
            ended: Mutex::default(),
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
    fn ended(&self, pid: u32, _created: u64) -> bool {
        self.ended.lock().unwrap().contains(&pid)
    }
    fn needs_times(&self) -> bool {
        false
    }
    fn show(&self, pids: &[u32], _times: &BTreeMap<String, u64>) -> Result<(), ActionError> {
        self.shown.lock().unwrap().push(pids.to_vec());
        self.result
    }
}

pub(super) fn config(spool: &Path) -> ClaudeConfig {
    ClaudeConfig::new(spool.to_path_buf())
}

pub(super) fn tracker(spool: &Path) -> Tracker {
    Tracker::new(config(spool), Arc::new(NoFocus))
}

pub(super) fn hook(event: &str, sid: &str, extra: Value) -> Value {
    let mut v =
        json!({"session_id": sid, "cwd": r"E:\Wampoon\htdocs\fire-api", "hook_event_name": event});
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

pub(super) fn emit(spool: &Path, event: &str, ts: f64, extra: Value) {
    emit_for(spool, event, SID, ts, extra);
}

pub(super) fn emit_for(spool: &Path, event: &str, sid: &str, ts: f64, extra: Value) {
    let ev = hook_event(&hook(event, sid, extra), ts, None).unwrap();
    write_event(&ev, spool).unwrap();
    // names are time-ordered; make sure two events in the same nanosecond tick still differ
    std::thread::sleep(Duration::from_millis(1));
}

pub(super) fn ev(name: &str, ts: f64, extra: impl FnOnce(&mut Event)) -> Event {
    let mut e = Event {
        ts,
        event: name.into(),
        session: Some(SID.into()),
        ..Event::default()
    };
    extra(&mut e);
    e
}

pub(super) fn rows(t: &Tracker, now: f64) -> Vec<Value> {
    t.payload(now)["sessions"].as_array().unwrap().clone()
}

pub(super) fn with_focus(focus: Arc<FakeFocus>, delay: f64) -> Tracker {
    let mut cfg = config(Path::new("."));
    cfg.done_delay_s = delay;
    cfg.flash_lights = vec!["desk".into()];
    Tracker::new(cfg, focus)
}

pub(super) fn idle(ts: f64, sid: &str) -> Event {
    Event {
        ts,
        event: "Notification".into(),
        session: Some(sid.into()),
        notification_type: Some("idle_prompt".into()),
        ..Event::default()
    }
}
