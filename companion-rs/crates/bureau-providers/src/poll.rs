//! A blocking read in its own worker thread, one at a time, with a time limit (feeds.py `Poller`).
//!
//! A read that takes longer than the limit is not cancelled (a thread can't be): it stays
//! pending, no second one is started behind it, and its answer is picked up by a later round.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Instant;

pub struct Poller<T: Send + 'static> {
    request: Sender<()>,
    answer: Receiver<Result<T, String>>,
    pending: bool,
}

/// What a round of waiting found.
#[derive(Debug, PartialEq, Eq)]
pub enum Polled<T> {
    Done(T),
    /// The read failed (it returned an error or panicked).
    Failed(String),
    /// Still reading when the time was up.
    TimedOut,
}

impl<T: Send + 'static> Poller<T> {
    pub fn spawn(
        name: &str,
        mut read: impl FnMut() -> Result<T, String> + Send + 'static,
    ) -> std::io::Result<Self> {
        let (request, wanted) = mpsc::channel::<()>();
        let (reply, answer) = mpsc::channel();
        std::thread::Builder::new()
            .name(format!("read {name}"))
            .spawn(move || {
                // Ends when the poller is dropped (the request channel closes).
                while wanted.recv().is_ok() {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut read))
                        .unwrap_or_else(|_| Err("panicked".into()));
                    if reply.send(result).is_err() {
                        return;
                    }
                }
            })?;
        Ok(Self {
            request,
            answer,
            pending: false,
        })
    }

    /// Asks for a read, unless one is still running.
    pub fn start(&mut self) {
        if !self.pending && self.request.send(()).is_ok() {
            self.pending = true;
        }
    }

    /// Waits for the running read until `deadline`.
    pub fn finish(&mut self, deadline: Instant) -> Polled<T> {
        if !self.pending {
            return Polled::Failed("its worker stopped".into());
        }
        match self
            .answer
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(result) => {
                self.pending = false;
                match result {
                    Ok(value) => Polled::Done(value),
                    Err(e) => Polled::Failed(e),
                }
            }
            Err(RecvTimeoutError::Timeout) => Polled::TimedOut,
            Err(RecvTimeoutError::Disconnected) => {
                self.pending = false;
                Polled::Failed("its worker stopped".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn soon(ms: u64) -> Instant {
        Instant::now() + Duration::from_millis(ms)
    }

    #[test]
    fn a_slow_read_times_out_then_its_answer_is_picked_up_without_a_second_read() {
        let mut n = 0;
        let mut p = Poller::spawn("t", move || {
            n += 1;
            std::thread::sleep(Duration::from_millis(250));
            Ok(n)
        })
        .unwrap();
        p.start();
        assert_eq!(p.finish(soon(30)), Polled::TimedOut);
        p.start(); // still pending: must not queue another read
        assert_eq!(p.finish(soon(1000)), Polled::Done(1));
        p.start();
        assert_eq!(p.finish(soon(1000)), Polled::Done(2));
    }

    #[test]
    fn errors_and_panics_are_reported_and_the_worker_goes_on() {
        let mut n = 0;
        let mut p = Poller::spawn("t", move || {
            n += 1;
            match n {
                1 => Err("no".into()),
                2 => panic!("boom"),
                _ => Ok(n),
            }
        })
        .unwrap();
        for want in [
            Polled::Failed("no".into()),
            Polled::Failed("panicked".into()),
            Polled::Done(3),
        ] {
            p.start();
            assert_eq!(p.finish(soon(1000)), want);
        }
    }
}
