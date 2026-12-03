//! One Feed per outbound message type, each on its own period (feeds.py's Feed/FeedRunner).

use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::protocol::Message;

pub trait Feed: Send + 'static {
    fn name(&self) -> &'static str;
    fn period(&self) -> Duration;
    /// What this feed adds to `hello` (empty if it can't provide anything here).
    fn capabilities(&self) -> Vec<&'static str>;
    /// The message to send now; None when there is nothing new.
    fn next(&mut self) -> Result<Option<Message>, String>;
}

/// Runs every feed until the receiving side (the session) is gone. `on_error` hears each failure.
pub async fn run_feeds<F>(feeds: Vec<Box<dyn Feed>>, tx: mpsc::Sender<Message>, on_error: F)
where
    F: Fn(&'static str, &str) + Send + Sync + Clone + 'static,
{
    let mut tasks = JoinSet::new();
    for mut feed in feeds {
        let tx = tx.clone();
        let on_error = on_error.clone();
        tasks.spawn(async move {
            let mut tick = tokio::time::interval(feed.period());
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                match feed.next() {
                    Ok(Some(msg)) => {
                        if tx.send(msg).await.is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => on_error(feed.name(), &e),
                }
                if tx.is_closed() {
                    return;
                }
            }
        });
    }
    drop(tx);
    while tasks.join_next().await.is_some() {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    struct Counter(u32);
    impl Feed for Counter {
        fn name(&self) -> &'static str {
            "counter"
        }
        fn period(&self) -> Duration {
            Duration::from_millis(10)
        }
        fn capabilities(&self) -> Vec<&'static str> {
            vec![]
        }
        fn next(&mut self) -> Result<Option<Message>, String> {
            self.0 += 1;
            match self.0 {
                2 => Err("a hiccup".into()), // reported, the feed goes on
                3 => Ok(None),               // nothing new this time
                _ => Ok(Some(Message::new("counter", Map::new()))),
            }
        }
    }

    #[tokio::test]
    async fn feeds_survive_errors_and_stop_when_the_session_ends() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let errors = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = errors.clone();
        let task = tokio::spawn(run_feeds(vec![Box::new(Counter(0))], tx, move |name, e| {
            seen.lock().unwrap().push(format!("{name}: {e}"))
        }));
        for _ in 0..3 {
            assert_eq!(rx.recv().await.unwrap().kind, "counter");
        }
        drop(rx);
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(errors.lock().unwrap().as_slice(), ["counter: a hiccup"]);
    }
}
