//! Plan usage: the windows' pace and where each is heading.

use serde_json::{Map, Value};

use super::{ALERT_FRESH_S, Tracker, USAGE_ALERT_GAP_S};
use crate::claude::Window;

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

impl Tracker {
    // ---- pace ----------------------------------------------------------------------
    /// Keeps the plan windows' readings (a minute apart, or when the percentage moves).
    pub(super) fn note_history(&mut self, plan: &[(String, Window)], ts: f64) {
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
    pub(super) fn add_pace(
        &self,
        entry: &mut Map<String, Value>,
        window: &str,
        w: &Window,
        now: f64,
    ) {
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

    /// True once when the current session (5-hour window) reached `usage_alert_pct` in a reading
    /// no older than `ALERT_FRESH_S` (a reading replayed after a long gap is not news).
    pub(super) fn take_usage_alert(&mut self, now: f64) -> bool {
        self.usage_alert
            .take()
            .is_some_and(|ts| now - ts <= ALERT_FRESH_S)
    }

    /// Did the 5-hour window reach the line? Once per window (by its reset time), whatever
    /// readings come after, even across companion restarts (kept in the state file).
    pub(super) fn check_usage_alert(&mut self, plan: &[(String, Window)], ts: f64) {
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
        self.usage_alert = Some(ts);
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::super::*;
    use super::*;
    use crate::claude::{Event, STATUS_EVENT};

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
        assert!(!t.take_usage_alert(T0));
        t.apply(&reading(T0 + 1.0, 91.0, T0 + 3600.0));
        assert!(t.take_usage_alert(T0 + 1.0));
        assert!(!t.take_usage_alert(T0 + 1.0), "once");
        t.apply(&reading(T0 + 2.0, 95.0, T0 + 3601.0));
        assert!(!t.take_usage_alert(T0 + 2.0), "same window");
        t.apply(&reading(T0 + 20000.0, 92.0, T0 + 20000.0 + 3600.0));
        assert!(t.take_usage_alert(T0 + 20000.0), "a new window");
    }

    /// Readings are applied up to 8 hours old now: one from a long gap is not news.
    #[test]
    fn a_usage_line_crossed_long_ago_does_not_flash() {
        let mut cfg = config(Path::new("."));
        cfg.usage_alert_pct = 90;
        let mut t = Tracker::new(cfg, Arc::new(NoFocus));
        t.apply(&Event {
            ts: T0,
            event: STATUS_EVENT.into(),
            rate_limits: Some(vec![(
                "five_hour".into(),
                Window {
                    pct: 95.0,
                    resets_at: T0 + 3600.0,
                },
            )]),
            ..Event::default()
        });
        assert!(!t.take_usage_alert(T0 + 40.0 * 60.0));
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
        assert!(t.take_usage_alert(T0));
        // a different reset time each second: A, B, A, B...
        for i in 1..20 {
            let reset = T0 + if i % 2 == 1 { 9000.0 } else { 3600.0 };
            t.apply(&reading(T0 + f64::from(i), reset));
            assert!(!t.take_usage_alert(T0 + f64::from(i)), "second {i}");
        }
        t.apply(&reading(T0 + 21.0, T0 + 9000.0));
        assert!(
            t.take_usage_alert(T0 + 21.0),
            "after the gap it may come again"
        );
    }
}
