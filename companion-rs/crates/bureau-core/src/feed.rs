//! One Feed per outbound message type, each on its own period (feeds.py's Feed/FeedRunner).

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::protocol::Message;
use crate::reconnect::Level;

/// How long one `Feed::next` may take. A feed that is stuck longer is stopped (its thread can't
/// be), so the other feeds, and the heartbeat among them, carry on.
pub const FEED_TIMEOUT: Duration = Duration::from_secs(5);

pub trait Feed: Send + 'static {
    fn name(&self) -> &'static str;
    fn period(&self) -> Duration;
    /// What this feed adds to `hello` (empty if it can't provide anything here).
    fn capabilities(&self) -> Vec<&'static str>;
    /// The message to send now. A feed returns `None` itself when nothing changed: the runner
    /// doesn't de-duplicate (feeds.py's change detection isn't ported in M0). Runs on a worker
    /// thread, so it may block (briefly: see `FEED_TIMEOUT`).
    fn next(&mut self) -> Result<Option<Message>, String>;
}

/// Logs a part going wrong (or recovering) once, not every second (feeds.py `Troubles`).
#[derive(Debug, Default)]
pub struct Troubles {
    failing: HashMap<&'static str, String>,
}

impl Troubles {
    /// `Some(error)` after a failure, `None` after a good read. Returns what to log, only when
    /// the state changed: the first failure, a different error text, or recovery.
    pub fn report(&mut self, name: &'static str, error: Option<&str>) -> Option<(Level, String)> {
        match error {
            None => self
                .failing
                .remove(name)
                .map(|_| (Level::Info, format!("{name} is working again"))),
            Some(text) => {
                if self.failing.get(name).is_some_and(|last| last == text) {
                    return None;
                }
                self.failing.insert(name, text.to_string());
                Some((Level::Warn, format!("{name} failed: {text}")))
            }
        }
    }
}

/// The usual `on_error` for `run_feeds`: `Troubles` writing to the log.
pub fn log_troubles() -> impl Fn(&'static str, Option<&str>) + Clone + Send + Sync + 'static {
    let troubles = Arc::new(Mutex::new(Troubles::default()));
    move |name, error| {
        let line = troubles
            .lock()
            .map(|mut t| t.report(name, error))
            .unwrap_or(None);
        match line {
            Some((Level::Info, text)) => tracing::info!("{text}"),
            Some((_, text)) => tracing::warn!("{text}"),
            None => {}
        }
    }
}

/// Runs every feed until the receiving side (the session) is gone. `on_error` hears
/// `Some(error)` for each failure and `None` after each good read.
pub async fn run_feeds<F>(feeds: Vec<Box<dyn Feed>>, tx: mpsc::Sender<Message>, on_error: F)
where
    F: Fn(&'static str, Option<&str>) + Send + Sync + Clone + 'static,
{
    let mut tasks = JoinSet::new();
    for mut feed in feeds {
        let tx = tx.clone();
        let on_error = on_error.clone();
        tasks.spawn(async move {
            let name = feed.name();
            let mut tick = tokio::time::interval(feed.period());
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = tick.tick() => {}
                    () = tx.closed() => return,
                }
                // The feed goes to a worker thread and comes back with its result, so a panic
                // is caught and a hang costs only this feed.
                let work = tokio::task::spawn_blocking(move || {
                    let result = catch_unwind(AssertUnwindSafe(|| feed.next()));
                    (feed, result)
                });
                let (back, result) = match tokio::time::timeout(FEED_TIMEOUT, work).await {
                    Err(_) => {
                        on_error(
                            name,
                            Some(&format!(
                                "didn't answer within {} s; stopped",
                                FEED_TIMEOUT.as_secs()
                            )),
                        );
                        return;
                    }
                    Ok(Err(e)) => {
                        on_error(name, Some(&format!("its worker failed: {e}; stopped")));
                        return;
                    }
                    Ok(Ok(done)) => done,
                };
                feed = back;
                match result {
                    Ok(Ok(Some(msg))) => {
                        on_error(name, None);
                        if tx.send(msg).await.is_err() {
                            return;
                        }
                    }
                    Ok(Ok(None)) => on_error(name, None),
                    Ok(Err(e)) => on_error(name, Some(&e)),
                    Err(_) => on_error(name, Some("panicked")),
                }
            }
        });
    }
    drop(tx);
    while let Some(joined) = tasks.join_next().await {
        if let Err(e) = joined {
            on_error("feeds", Some(&format!("a feed's task failed: {e}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    type Log = Arc<Mutex<Vec<String>>>;

    fn recorder() -> (
        Log,
        impl Fn(&'static str, Option<&str>) + Clone + Send + Sync + 'static,
    ) {
        let log: Log = Arc::default();
        let seen = log.clone();
        (log, move |name, e| {
            seen.lock()
                .unwrap()
                .push(format!("{name}: {}", e.unwrap_or("ok")));
        })
    }

    /// What `next` does on its n-th call (1-based).
    struct Script {
        name: &'static str,
        calls: u32,
        step: Box<dyn FnMut(u32) -> Result<Option<Message>, String> + Send>,
    }
    impl Script {
        fn boxed(
            name: &'static str,
            step: impl FnMut(u32) -> Result<Option<Message>, String> + Send + 'static,
        ) -> Box<dyn Feed> {
            Box::new(Script {
                name,
                calls: 0,
                step: Box::new(step),
            })
        }
    }
    impl Feed for Script {
        fn name(&self) -> &'static str {
            self.name
        }
        fn period(&self) -> Duration {
            Duration::from_secs(1)
        }
        fn capabilities(&self) -> Vec<&'static str> {
            vec![]
        }
        fn next(&mut self) -> Result<Option<Message>, String> {
            self.calls += 1;
            (self.step)(self.calls)
        }
    }

    fn msg(kind: &str) -> Result<Option<Message>, String> {
        Ok(Some(Message::new(kind, Map::new())))
    }

    async fn until(mut done: impl FnMut() -> bool) {
        for _ in 0..1000 {
            if done() {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the condition never came true");
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_feed_doesnt_stop_another_and_ends_with_the_session() {
        let (tx, mut rx) = mpsc::channel(8);
        let (log, on_error) = recorder();
        let feeds = vec![
            Script::boxed("bad", |_| Err("boom".into())),
            Script::boxed("good", |_| msg("good")),
        ];
        let task = tokio::spawn(run_feeds(feeds, tx, on_error));
        for _ in 0..3 {
            assert_eq!(rx.recv().await.unwrap().kind, "good");
        }
        drop(rx);
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap();
        let log = log.lock().unwrap();
        assert!(log.iter().any(|l| l == "bad: boom"), "{log:?}");
        assert!(log.iter().any(|l| l == "good: ok"), "{log:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_panicking_feed_is_reported_and_carries_on() {
        let (tx, mut rx) = mpsc::channel(8);
        let (log, on_error) = recorder();
        let feeds = vec![Script::boxed("flaky", |n| {
            assert!(n != 2, "deliberate panic in a test feed");
            msg("flaky")
        })];
        let task = tokio::spawn(run_feeds(feeds, tx, on_error));
        for _ in 0..3 {
            assert_eq!(rx.recv().await.unwrap().kind, "flaky"); // 1st, then 3rd and 4th
        }
        drop(rx);
        task.await.unwrap();
        let log = log.lock().unwrap();
        assert!(log.iter().any(|l| l == "flaky: panicked"), "{log:?}");
        assert!(
            log.last().unwrap() != "flaky: panicked",
            "recovered: {log:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_hanging_feed_is_reported_after_the_timeout_while_others_send() {
        let (tx, mut rx) = mpsc::channel(8);
        let (log, on_error) = recorder();
        let (release, stuck) = std::sync::mpsc::channel::<()>();
        let feeds = vec![
            Script::boxed("stuck", move |_| {
                let _ = stuck.recv(); // until the test lets go
                Ok(None)
            }),
            Script::boxed("good", |_| msg("good")),
        ];
        let task = tokio::spawn(run_feeds(feeds, tx, on_error));
        assert_eq!(rx.recv().await.unwrap().kind, "good");
        // A blocked worker thread keeps the paused clock from running by itself.
        tokio::time::advance(FEED_TIMEOUT + Duration::from_secs(1)).await;
        until(|| {
            log.lock()
                .unwrap()
                .iter()
                .any(|l| l.starts_with("stuck: didn't answer"))
        })
        .await;
        assert_eq!(rx.recv().await.unwrap().kind, "good", "the others go on");
        drop(release);
        drop(rx);
        tokio::time::timeout(Duration::from_secs(30), task)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn troubles_log_once_per_state_change() {
        let mut t = Troubles::default();
        assert_eq!(t.report("stats", None), None, "good reads say nothing");
        let first = t.report("stats", Some("no sensor")).unwrap();
        assert_eq!(first, (Level::Warn, "stats failed: no sensor".to_string()));
        assert_eq!(
            t.report("stats", Some("no sensor")),
            None,
            "same text: silent"
        );
        assert_eq!(
            t.report("stats", Some("other")).unwrap().1,
            "stats failed: other"
        );
        assert_eq!(
            t.report("media", Some("x")).unwrap().0,
            Level::Warn,
            "per feed"
        );
        assert_eq!(
            t.report("stats", None),
            Some((Level::Info, "stats is working again".to_string()))
        );
        assert_eq!(t.report("stats", None), None, "recovery is reported once");
    }
}
