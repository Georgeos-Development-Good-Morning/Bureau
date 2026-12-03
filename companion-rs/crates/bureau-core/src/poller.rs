//! A blocking read on a worker thread of its own: one at a time, with a time limit
//! (feeds.py `Poller`). A read that overruns is not cancelled (a thread can't be); its late
//! answer is what the next `finish` returns, and no second read is started meanwhile.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub struct Poller<T: Send + 'static> {
    name: String,
    request: Sender<()>,
    result: Receiver<Result<T, String>>,
    pending: bool,
    /// The read in flight was asked for before the current question: its answer is for an
    /// older one (a cover of the previous track) and is dropped.
    stale: bool,
}

impl<T: Send + 'static> Poller<T> {
    pub fn new(name: impl Into<String>, mut read: impl FnMut() -> T + Send + 'static) -> Self {
        let (request, wanted) = mpsc::channel::<()>();
        let (answer, result) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("bureau-poller".into())
            .spawn(move || {
                while wanted.recv().is_ok() {
                    let r = catch_unwind(AssertUnwindSafe(&mut read))
                        .map_err(|_| "panicked".to_string());
                    if answer.send(r).is_err() {
                        break;
                    }
                }
            });
        if let Err(e) = spawned {
            // The channels are closed with the dropped closure: every poll then answers
            // "thread ended", an error the feed reports, instead of a panic.
            tracing::warn!("couldn't start a poller thread: {e}");
        }
        Self {
            name: name.into(),
            request,
            result,
            pending: false,
            stale: false,
        }
    }

    /// Asks for a reading unless one is already on its way. Never blocks.
    pub fn start(&mut self) {
        if !self.pending && self.request.send(()).is_ok() {
            self.pending = true;
        }
    }

    /// Waits until `deadline` for the reading `start` asked for.
    pub fn finish(&mut self, deadline: Instant) -> Result<T, String> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.result.recv_timeout(left) {
                Ok(r) => {
                    self.pending = false;
                    if self.stale {
                        // A read that began for an earlier question: throw it away, ask again.
                        self.stale = false;
                        self.start();
                        continue;
                    }
                    return r;
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!("{} took longer than allowed", self.name));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.pending = false;
                    self.stale = false;
                    return Err(format!("{}'s thread ended", self.name));
                }
            }
        }
    }

    pub fn poll(&mut self, limit: Duration) -> Result<T, String> {
        self.start();
        self.finish(Instant::now() + limit)
    }

    /// Like `poll`, but for a reader whose answer depends on what was asked about: a read still
    /// running from an earlier call (it timed out) is not waited for as if it were this one's;
    /// its late answer is dropped and a fresh read is made (Python's `wait_for` drops it too).
    pub fn poll_fresh(&mut self, limit: Duration) -> Result<T, String> {
        if self.pending {
            self.stale = true;
        }
        self.poll(limit)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn gives_the_reading() {
        let mut p = Poller::new("t", || 42);
        assert_eq!(p.poll(Duration::from_secs(2)), Ok(42));
    }

    #[test]
    fn a_slow_read_times_out_and_is_not_started_twice() {
        let calls = Arc::new(AtomicU32::new(0));
        let seen = calls.clone();
        let mut p = Poller::new("slow", move || {
            seen.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(400));
            7
        });
        assert!(
            p.poll(Duration::from_millis(50))
                .unwrap_err()
                .contains("took longer")
        );
        assert!(p.poll(Duration::from_millis(50)).is_err()); // still the same read
        assert_eq!(p.poll(Duration::from_secs(3)), Ok(7)); // its late answer
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "one read, however many polls"
        );
        assert_eq!(p.poll(Duration::from_secs(3)), Ok(7)); // now a second read starts
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_late_answer_is_dropped_by_poll_fresh_and_a_new_read_is_made() {
        let calls = Arc::new(AtomicU32::new(0));
        let seen = calls.clone();
        let mut p = Poller::new("late", move || {
            let n = seen.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                std::thread::sleep(Duration::from_millis(300));
            }
            n
        });
        assert!(p.poll_fresh(Duration::from_millis(50)).is_err());
        // the first read (0) finishes late; its answer is not this question's
        assert_eq!(p.poll_fresh(Duration::from_secs(3)), Ok(1));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_panic_is_an_error_and_the_thread_carries_on() {
        let n = Arc::new(AtomicU32::new(0));
        let seen = n.clone();
        let mut p = Poller::new("flaky", move || {
            assert!(
                seen.fetch_add(1, Ordering::SeqCst) != 0,
                "first read panics"
            );
            1
        });
        assert_eq!(p.poll(Duration::from_secs(2)), Err("panicked".to_string()));
        assert_eq!(p.poll(Duration::from_secs(2)), Ok(1));
    }

    #[test]
    fn starting_all_then_finishing_all_runs_them_side_by_side() {
        // Each read waits for the other: only two threads running together get past it.
        let meet = Arc::new(std::sync::Barrier::new(2));
        let read = |m: Arc<std::sync::Barrier>| {
            move || {
                m.wait();
                1
            }
        };
        let (mut a, mut b) = (
            Poller::new("a", read(meet.clone())),
            Poller::new("b", read(meet)),
        );
        a.start();
        b.start();
        let deadline = Instant::now() + Duration::from_secs(10);
        assert_eq!((a.finish(deadline), b.finish(deadline)), (Ok(1), Ok(1)));
    }
}
