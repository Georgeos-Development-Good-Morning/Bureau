//! What the companion does with the messages the board sends after `welcome`.

use std::sync::Arc;

use bureau_core::actions::parse_action;
use bureau_core::cover::CoverSignal;
use bureau_core::diag::{clean_diag, rssi};
use bureau_core::feed::Outgoing;
use bureau_core::protocol::Message;
use bureau_core::session::BoardHandler;
use serde_json::{Map, Value};
use tokio::sync::mpsc;

use crate::dispatch::Dispatcher;

type DiagSink = Box<dyn Fn(&Map<String, Value>) + Send + Sync>;

pub struct CompanionHandler {
    signal: CoverSignal,
    diag_sink: Option<DiagSink>,
    dispatcher: Option<Arc<Dispatcher>>,
}

impl CompanionHandler {
    pub fn new(signal: CoverSignal) -> Self {
        Self {
            signal,
            diag_sink: None,
            dispatcher: None,
        }
    }

    /// Without one, `action` messages are ignored (nothing to carry them out).
    pub fn with_dispatcher(mut self, d: Arc<Dispatcher>) -> Self {
        self.dispatcher = Some(d);
        self
    }

    /// Called with each cleaned `diag` (stage C writes `board-diag.json` from it).
    pub fn with_diag_sink(mut self, sink: DiagSink) -> Self {
        self.diag_sink = Some(sink);
        self
    }
}

impl BoardHandler for CompanionHandler {
    fn handle(&self, msg: Message, out: mpsc::Sender<Outgoing>) {
        match msg.kind.as_str() {
            "diag" => {
                let clean = clean_diag(&msg.data);
                if clean.is_empty() {
                    return;
                }
                self.signal.set(rssi(&clean));
                tracing::debug!("board diag received");
                if let Some(sink) = &self.diag_sink {
                    sink(&clean);
                }
            }
            "action" => {
                let (Some(d), Some(req)) = (self.dispatcher.clone(), parse_action(&msg.data))
                else {
                    return;
                };
                // `handle` must not block: the work and its answer go on their own task.
                tokio::spawn(async move {
                    if let Some(reply) = d.handle(req).await {
                        let _ = out.send(Outgoing::Json(reply)).await;
                    }
                });
            }
            other => tracing::debug!(
                "ignoring a {} message",
                bureau_core::text::printable(other, 32)
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(kind: &str, data: serde_json::Value) -> Message {
        Message::new(kind, data.as_object().unwrap().clone())
    }

    #[test]
    fn a_diag_feeds_the_covers_signal_and_the_sink() {
        let signal = CoverSignal::new();
        let kept = std::sync::Arc::new(std::sync::Mutex::new(None));
        let sink = kept.clone();
        let h = CompanionHandler::new(signal.clone()).with_diag_sink(Box::new(move |d| {
            *sink.lock().unwrap() = Some(d.clone());
        }));
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        h.handle(
            msg("diag", json!({"firmware": "0.1.0", "rssi": -72, "evil": 1})),
            tx,
        );
        let mut cover = bureau_core::cover::Cover::new(signal);
        cover.begin(Some(352));
        // the next frame call applies the signal
        let _ = cover.frame(None, None, std::time::Instant::now(), || None);
        assert_eq!(cover.size(), bureau_core::art::ART_SIZE);
        let d = kept.lock().unwrap().clone().unwrap();
        assert_eq!(d.get("rssi"), Some(&json!(-72)));
        assert!(d.get("evil").is_none());
    }

    #[tokio::test]
    async fn an_action_is_answered_on_the_outgoing_channel() {
        use crate::dispatch::Dispatcher;
        use crate::media::MediaState;
        let runner = std::sync::Arc::new(crate::shortcut::tests_support::NoopRunner);
        let d = Dispatcher::new(vec![], runner, None, MediaState::default(), None);
        let h = CompanionHandler::new(CoverSignal::new()).with_dispatcher(std::sync::Arc::new(d));
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        h.handle(msg("action", json!({"kind": "shortcut", "id": "nope"})), tx);
        let Outgoing::Json(reply) =
            tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
                .await
                .unwrap()
                .unwrap()
        else {
            panic!("a JSON reply")
        };
        assert_eq!(reply.kind, "action_result");
        assert_eq!(reply.data["error"], json!("unknown id"));
    }

    #[tokio::test]
    async fn an_alert_or_a_malformed_action_gets_no_reply() {
        let h = CompanionHandler::new(CoverSignal::new());
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        h.handle(
            msg("action", json!({"kind": "alert", "id": "dismiss"})),
            tx.clone(),
        );
        h.handle(msg("action", json!({"kind": 3})), tx);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn other_messages_are_ignored() {
        let h = CompanionHandler::new(CoverSignal::new());
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        h.handle(msg("surprise", json!({})), tx);
        assert!(rx.try_recv().is_err());
    }
}
