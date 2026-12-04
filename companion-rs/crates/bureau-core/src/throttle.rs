//! A budget for warnings the board can provoke (a bad frame, an unknown id): a flood of them
//! must not fill the log file. At most `max` lines per window, then one "suppressed N more".

use std::fmt::Arguments;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const WARN_MAX: u32 = 5;
pub const WARN_WINDOW: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Log it.
    Log,
    /// Log it, after one line saying this many were left out in the window before.
    LogAfterSuppressed(u32),
    /// Leave it out (counted).
    Suppress,
}

struct State {
    window_start: Option<Instant>,
    logged: u32,
    suppressed: u32,
}

pub struct WarnBudget {
    max: u32,
    window: Duration,
    state: Mutex<State>,
}

impl Default for WarnBudget {
    fn default() -> Self {
        Self::new(WARN_MAX, WARN_WINDOW)
    }
}

impl WarnBudget {
    pub fn new(max: u32, window: Duration) -> Self {
        Self {
            max,
            window,
            state: Mutex::new(State {
                window_start: None,
                logged: 0,
                suppressed: 0,
            }),
        }
    }

    pub fn check(&self, now: Instant) -> Verdict {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let expired = s
            .window_start
            .is_none_or(|t| now.saturating_duration_since(t) >= self.window);
        let mut left_out = 0;
        if expired {
            left_out = s.suppressed;
            *s = State {
                window_start: Some(now),
                logged: 0,
                suppressed: 0,
            };
        }
        if s.logged < self.max {
            s.logged += 1;
            if left_out > 0 {
                Verdict::LogAfterSuppressed(left_out)
            } else {
                Verdict::Log
            }
        } else {
            s.suppressed = s.suppressed.saturating_add(1);
            Verdict::Suppress
        }
    }

    /// `tracing::warn!` within the budget, for warnings the board provokes.
    pub fn warn(&self, text: Arguments<'_>) {
        self.warn_from("the board", text);
    }

    /// `tracing::warn!` within the budget; the line that sums up what was left out says it came
    /// from `source` ("a web service").
    pub fn warn_from(&self, source: &str, text: Arguments<'_>) {
        match self.check(Instant::now()) {
            Verdict::Log => tracing::warn!("{text}"),
            Verdict::LogAfterSuppressed(n) => {
                tracing::warn!("suppressed {n} more warnings from {source}");
                tracing::warn!("{text}");
            }
            Verdict::Suppress => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flood_is_cut_to_the_budget_and_then_summarised_once() {
        let b = WarnBudget::new(3, Duration::from_secs(10));
        let t0 = Instant::now();
        let first: Vec<_> = (0..10)
            .map(|i| b.check(t0 + Duration::from_millis(i)))
            .collect();
        assert_eq!(&first[..3], &[Verdict::Log; 3]);
        assert!(first[3..].iter().all(|v| *v == Verdict::Suppress));
        // the next window: one summary of the 7 left out, then the budget starts again
        let t1 = t0 + Duration::from_secs(10);
        assert_eq!(b.check(t1), Verdict::LogAfterSuppressed(7));
        assert_eq!(b.check(t1), Verdict::Log);
        assert_eq!(b.check(t1), Verdict::Log);
        assert_eq!(b.check(t1), Verdict::Suppress);
    }

    #[test]
    fn a_quiet_board_is_never_throttled() {
        let b = WarnBudget::new(2, Duration::from_secs(10));
        let t0 = Instant::now();
        for i in 0..20 {
            assert_eq!(b.check(t0 + Duration::from_secs(11 * i)), Verdict::Log);
        }
    }
}
