//! An answer that costs a keychain read, kept for a while: the window asks for the status every
//! few seconds.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

pub struct Expiring<T> {
    fresh: Duration,
    /// When it was read, and the answer.
    seen: Mutex<Option<(Instant, T)>>,
}

impl<T: Clone> Expiring<T> {
    pub fn new(fresh: Duration) -> Self {
        Self {
            fresh,
            seen: Mutex::new(None),
        }
    }

    /// The answer kept, or `read`'s when it is older than `fresh` (or was forgotten). A second
    /// caller waits for the first one's read instead of doing its own.
    pub fn get(&self, now: Instant, read: impl FnOnce() -> T) -> T {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, value)) = seen.as_ref()
            && now.saturating_duration_since(*at) < self.fresh
        {
            return value.clone();
        }
        let value = read();
        *seen = Some((now, value.clone()));
        value
    }

    /// Something changed it: the next `get` reads.
    pub fn forget(&self) {
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_kept_while_fresh_and_read_again_once_stale_or_forgotten() {
        let cache = Expiring::new(Duration::from_secs(30));
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        assert_eq!(cache.get(t0, || 1), 1);
        assert_eq!(cache.get(at(29), || 2), 1, "fresh");
        assert_eq!(cache.get(at(30), || 3), 3, "stale");
        assert_eq!(cache.get(at(59), || 4), 3, "fresh from the last read");
        cache.forget();
        assert_eq!(cache.get(at(59), || 5), 5, "forgotten");
    }
}
