//! A blocking read on a worker thread of its own: one at a time, with a time limit.
//! A read that overruns is not cancelled (a thread can't be); its late
//! answer is what the next `finish` returns, and no second read is started meanwhile.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Reader<T> = Arc<Mutex<Box<dyn FnMut() -> T + Send>>>;

/// The thread, and the two ends of the channels it is talked to through. Dropping the request
/// end is what stops the thread.
struct Worker<T> {
    request: Sender<()>,
    result: Receiver<Result<T, String>>,
}

pub struct Poller<T: Send + 'static> {
    name: String,
    /// What the thread calls. It lives here, not in the thread, so `pause` can end the thread
    /// and `start` can begin another over the same reader (and the same state inside it).
    read: Reader<T>,
    /// None while paused (no thread exists), or if no thread could be started.
    worker: Option<Worker<T>>,
    /// The answer end of a thread let go by `pause` in the middle of a read: until it ends, no
    /// other thread is started (it would only wait for the reader, one more each time).
    leaving: Option<Receiver<Result<T, String>>>,
    pending: bool,
    /// The read in flight was asked for before the current question: its answer is for an
    /// older one (a cover of the previous track) and is dropped.
    stale: bool,
}

impl<T: Send + 'static> Poller<T> {
    /// The thread starts on the first `start` (or `poll`), not here: a feed that is built and
    /// never asked costs no thread.
    pub fn new(name: impl Into<String>, read: impl FnMut() -> T + Send + 'static) -> Self {
        Self {
            name: name.into(),
            read: Arc::new(Mutex::new(Box::new(read))),
            worker: None,
            leaving: None,
            pending: false,
            stale: false,
        }
    }

    fn spawn(&self) -> Option<Worker<T>> {
        let (request, wanted) = mpsc::channel::<()>();
        let (answer, result) = mpsc::channel();
        let read = self.read.clone();
        let spawned = std::thread::Builder::new()
            .name("bureau-poller".into())
            .spawn(move || {
                while wanted.recv().is_ok() {
                    let r = catch_unwind(AssertUnwindSafe(|| {
                        let mut f = read.lock().unwrap_or_else(|e| e.into_inner());
                        (*f)()
                    }))
                    .map_err(|_| "panicked".to_string());
                    if answer.send(r).is_err() {
                        break;
                    }
                }
            });
        match spawned {
            Ok(_) => Some(Worker { request, result }),
            Err(e) => {
                // Every poll then answers "thread ended", an error the feed reports, instead
                // of a panic.
                tracing::warn!("couldn't start a poller thread: {e}");
                None
            }
        }
    }

    /// Asks for a reading unless one is already on its way. Never blocks. Starts the thread if
    /// there is none (the first time, or after `pause`).
    pub fn start(&mut self) {
        if self.pending {
            return;
        }
        if let Some(old) = &self.leaving {
            if matches!(old.try_recv(), Err(TryRecvError::Empty)) {
                return; // `finish` waits for it
            }
            self.leaving = None;
        }
        if self.worker.is_none() {
            self.worker = self.spawn();
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|w| w.request.send(()).is_ok())
        {
            self.pending = true;
        }
    }

    /// Ends the thread until the next `start`: nothing runs and nothing is held while the
    /// caller has no use for readings (no board session). A read in flight finishes on its own
    /// and its answer is dropped.
    pub fn pause(&mut self) {
        if let Some(worker) = self.worker.take()
            && self.pending
        {
            self.leaving = Some(worker.result);
        }
        self.pending = false;
        self.stale = false;
    }

    /// Whether a thread exists (for tests and diagnostics).
    pub fn is_running(&self) -> bool {
        self.worker.is_some()
    }

    /// Waits until `deadline` for the reading `start` asked for.
    pub fn finish(&mut self, deadline: Instant) -> Result<T, String> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if let Some(old) = &self.leaving {
                if matches!(old.recv_timeout(left), Err(RecvTimeoutError::Timeout)) {
                    return Err(format!("{} took longer than allowed", self.name));
                }
                self.leaving = None;
                self.start();
                continue;
            }
            let Some(worker) = &self.worker else {
                self.pending = false;
                self.stale = false;
                return Err(format!("{}'s thread ended", self.name));
            };
            match worker.result.recv_timeout(left) {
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
                    self.worker = None; // the next `start` makes a new one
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

    #[test]
    fn a_paused_poller_has_no_thread_and_starts_again_on_the_next_poll() {
        let calls = Arc::new(AtomicU32::new(0));
        let seen = calls.clone();
        let mut p = Poller::new("pausable", move || seen.fetch_add(1, Ordering::SeqCst));
        assert!(!p.is_running(), "no thread before the first ask");
        assert_eq!(p.poll(Duration::from_secs(2)), Ok(0));
        assert!(p.is_running());
        p.pause();
        assert!(!p.is_running());
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "nothing reads while paused"
        );
        // resumed: the same reader (its counter carries on), a new thread
        assert_eq!(p.poll(Duration::from_secs(2)), Ok(1));
        assert!(p.is_running());
    }

    /// A reader that hangs, paused and resumed by every reconnect: one thread, not one each.
    #[test]
    fn no_thread_is_added_while_the_old_one_still_holds_the_reader() {
        let (release, hung) = mpsc::channel::<()>();
        let mut p = Poller::new("hung", move || {
            let _ = hung.recv();
            3
        });
        assert!(p.poll(Duration::from_millis(20)).is_err());
        for _ in 0..3 {
            p.pause();
            assert!(p.poll(Duration::from_millis(20)).is_err());
            assert!(!p.is_running(), "a second thread would wait for the first");
        }
        drop(release); // it lets go at last: its answer is dropped, a fresh read is made
        assert_eq!(p.poll(Duration::from_secs(3)), Ok(3));
        assert!(p.is_running());
    }

    #[test]
    fn pausing_during_a_read_drops_its_answer_and_never_runs_the_reader_twice_at_once() {
        let active = Arc::new(AtomicU32::new(0));
        let overlap = Arc::new(AtomicU32::new(0));
        let (a, o) = (active.clone(), overlap.clone());
        let mut p = Poller::new("overlap", move || {
            if a.fetch_add(1, Ordering::SeqCst) != 0 {
                o.fetch_add(1, Ordering::SeqCst);
            }
            std::thread::sleep(Duration::from_millis(200));
            a.fetch_sub(1, Ordering::SeqCst);
            5
        });
        p.start();
        std::thread::sleep(Duration::from_millis(50));
        p.pause(); // the read is mid-way
        assert_eq!(p.poll(Duration::from_secs(3)), Ok(5));
        assert_eq!(overlap.load(Ordering::SeqCst), 0);
    }
}
