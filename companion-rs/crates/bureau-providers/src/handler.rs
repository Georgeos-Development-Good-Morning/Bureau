//! What the companion does with the messages the board sends after `welcome`.

use bureau_core::cover::CoverSignal;
use bureau_core::diag::{clean_diag, rssi};
use bureau_core::feed::Outgoing;
use bureau_core::protocol::Message;
use bureau_core::session::BoardHandler;
use serde_json::{Map, Value};
use tokio::sync::mpsc;

type DiagSink = Box<dyn Fn(&Map<String, Value>) + Send + Sync>;

pub struct CompanionHandler {
    signal: CoverSignal,
    diag_sink: Option<DiagSink>,
}

impl CompanionHandler {
    pub fn new(signal: CoverSignal) -> Self {
        Self {
            signal,
            diag_sink: None,
        }
    }

    /// Called with each cleaned `diag` (stage C writes `board-diag.json` from it).
    pub fn with_diag_sink(mut self, sink: DiagSink) -> Self {
        self.diag_sink = Some(sink);
        self
    }
}

impl BoardHandler for CompanionHandler {
    fn handle(&self, msg: Message, _out: mpsc::Sender<Outgoing>) {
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

    #[test]
    fn other_messages_are_ignored() {
        let h = CompanionHandler::new(CoverSignal::new());
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        h.handle(msg("surprise", json!({})), tx);
        assert!(rx.try_recv().is_err());
    }
}
