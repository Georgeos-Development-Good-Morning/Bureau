//! Plan usage: the plan-wide windows the status line reports, a weekly limit on one model, where
//! each window is heading (its pace), and the usage alert. Knows nothing of sessions.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use super::{MODEL_WINDOW, USAGE_ALERT_GAP_S, age};
use crate::claude::{WINDOWS, Window};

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

/// What is known of the plan's usage. The state file keeps all but the history and the time of
/// the last alert (`store`).
#[derive(Debug, Default)]
pub(super) struct PlanUsage {
    /// The plan-wide windows.
    pub(super) plan: Vec<(String, Window)>,
    pub(super) plan_ts: f64,
    /// A weekly limit on one model: only another source reports it, kept on its own.
    pub(super) model: Option<(Window, String)>,
    pub(super) model_ts: f64,
    /// The usage line was reached and nobody has taken the alert yet.
    alert: bool,
    /// The reset time of the window the last alert was for.
    pub(super) alerted_for: Option<f64>,
    /// When (reading time) the last usage alert was raised; not kept between restarts.
    alert_ts: Option<f64>,
    hist: HashMap<String, Vec<(f64, f64, f64)>>,
}

impl PlanUsage {
    /// A status line's `rate_limits`, read at `ts`: the plan windows replace the ones known if
    /// the reading is not older, and may raise the alert (`alert_pct`, 0: never).
    pub(super) fn note(&mut self, limits: &[(String, Window)], ts: f64, alert_pct: u32) {
        let plan: Vec<(String, Window)> = limits
            .iter()
            .filter(|(k, _)| k != MODEL_WINDOW)
            .cloned()
            .collect();
        if !plan.is_empty() && ts >= self.plan_ts {
            self.check_alert(&plan, ts, alert_pct);
            self.note_history(&plan, ts);
            self.plan = plan;
            self.plan_ts = ts;
        }
    }

    /// The `claude` message's `usage`, per PROTOCOL.md; None when no window is known.
    pub(super) fn payload(&self, now: f64) -> Option<Map<String, Value>> {
        let mut usage = Map::new();
        for window in WINDOWS {
            let Some((_, w)) = self.plan.iter().find(|(k, _)| k == window) else {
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
        if let Some((m, label)) = &self.model
            && m.resets_at > now
            && !label.is_empty()
        {
            usage.insert(
                MODEL_WINDOW.into(),
                json!({"label": label, "pct": m.pct.round_ties_even() as i64,
                       "resets_in_s": (m.resets_at - now) as i64}),
            );
        }
        if usage.is_empty() {
            return None;
        }
        let since = if plan_known {
            self.plan_ts
        } else {
            self.model_ts
        };
        usage.insert("age_s".into(), age(now - since).into());
        Some(usage)
    }

    /// True once when the current session (5-hour window) reached the line.
    pub(super) fn take_alert(&mut self) -> bool {
        std::mem::take(&mut self.alert)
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
        if pace_of(window).is_none() || now - self.plan_ts > PACE_STALE_S {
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

    // ---- the usage alert -------------------------------------------------------------
    /// Did the 5-hour window reach the line? Once per window (by its reset time), whatever
    /// readings come after, even across companion restarts (kept in the state file).
    fn check_alert(&mut self, plan: &[(String, Window)], ts: f64, alert_pct: u32) {
        let limit = f64::from(alert_pct);
        let Some((_, new)) = plan.iter().find(|(k, _)| k == "five_hour") else {
            return;
        };
        if limit == 0.0 || new.pct < limit {
            return;
        }
        if self
            .alerted_for
            .is_some_and(|f| (f - new.resets_at).abs() < 600.0)
        {
            return;
        }
        if self
            .alert_ts
            .is_some_and(|t| (ts - t).abs() < USAGE_ALERT_GAP_S)
        {
            return; // too close to the last one; the next reading asks again
        }
        self.alerted_for = Some(new.resets_at);
        self.alert_ts = Some(ts);
        self.alert = true;
    }
}
