//! What the companion does with the messages the board sends after `welcome`.

use std::sync::Arc;

use bureau_core::actions::{ActionError, action_result, parse_action};
use bureau_core::cover::CoverSignal;
use bureau_core::diag::{clean_diag, rssi};
use bureau_core::feed::Outgoing;
use bureau_core::protocol::Message;
use bureau_core::session::BoardHandler;
use bureau_core::throttle::WarnBudget;
use serde_json::{Map, Value};
use tokio::sync::{Semaphore, mpsc};

use crate::dispatch::Router;

/// Actions being carried out at once. The board sends a few a second at most; more than this
/// is a flood, answered "too soon" instead of spawning a task for each.
pub const MAX_ACTIONS_IN_FLIGHT: usize = 8;

type DiagSink = Arc<dyn Fn(&Map<String, Value>) + Send + Sync>;

pub struct CompanionHandler {
    signal: CoverSignal,
    diag_sink: Option<DiagSink>,
    router: Option<Arc<Router>>,
    in_flight: Arc<Semaphore>,
    warnings: Arc<WarnBudget>,
}

impl CompanionHandler {
    pub fn new(signal: CoverSignal) -> Self {
        Self {
            signal,
            diag_sink: None,
            router: None,
            in_flight: Arc::new(Semaphore::new(MAX_ACTIONS_IN_FLIGHT)),
            warnings: Arc::default(),
        }
    }

    /// Without one, `action` messages are ignored (nothing to carry them out).
    pub fn with_router(mut self, r: Arc<Router>) -> Self {
        self.router = Some(r);
        self
    }

    /// Fewer (or more) actions at once than `MAX_ACTIONS_IN_FLIGHT`.
    pub fn with_max_in_flight(mut self, n: usize) -> Self {
        self.in_flight = Arc::new(Semaphore::new(n));
        self
    }

    /// A budget made once and shared by every session's handler, so it outlives a reconnect.
    pub fn with_warnings(mut self, budget: Arc<WarnBudget>) -> Self {
        self.warnings = budget;
        self
    }

    /// Called with each cleaned `diag` (stage C writes `board-diag.json` from it), on a blocking
    /// thread: it may write a file.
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
                    // A file write (fsync, rename retries) is not for the session's task. Not
                    // waited for: the sink limits its own writes.
                    let sink = Arc::clone(sink);
                    drop(tokio::task::spawn_blocking(move || sink(&clean)));
                }
            }
            "action" => {
                let (Some(d), Some(req)) =
                    (self.router.clone(), parse_action(&msg.data, &self.warnings))
                else {
                    return;
                };
                let Ok(permit) = self.in_flight.clone().try_acquire_owned() else {
                    self.warnings
                        .warn(format_args!("too many actions at once: answering too soon"));
                    if let Some(reply) = action_result(&req, Err(ActionError::new("too soon"))) {
                        let _ = out.try_send(Outgoing::Json(reply));
                    }
                    return;
                };
                // `handle` must not block: the work and its answer go on their own task.
                tokio::spawn(async move {
                    let _permit = permit;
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

    #[tokio::test]
    async fn a_diag_feeds_the_covers_signal_and_the_sink() {
        let signal = CoverSignal::new();
        let (kept_tx, kept_rx) = std::sync::mpsc::channel();
        let session_thread = std::thread::current().id();
        let h = CompanionHandler::new(signal.clone()).with_diag_sink(Arc::new(move |d| {
            let elsewhere = std::thread::current().id() != session_thread;
            let _ = kept_tx.send((d.clone(), elsewhere));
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
        let (d, elsewhere) = kept_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(elsewhere, "the sink runs off the session's thread");
        assert_eq!(d.get("rssi"), Some(&json!(-72)));
        assert!(d.get("evil").is_none());
    }

    #[tokio::test]
    async fn an_action_is_answered_on_the_outgoing_channel() {
        use crate::integration::shortcuts::ShortcutsHandler;
        let runner = std::sync::Arc::new(crate::shortcut::tests_support::NoopRunner);
        let shortcuts = Arc::new(ShortcutsHandler::new(vec![], runner));
        let h = CompanionHandler::new(CoverSignal::new())
            .with_router(Arc::new(Router::new(vec![shortcuts])));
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
    async fn actions_over_the_limit_get_too_soon_at_once() {
        use crate::integration::shortcuts::ShortcutsHandler;
        use crate::shortcut::ShortcutRunner;
        use bureau_core::shortcuts::{Shortcut, ShortcutKind};

        struct Slow;
        impl ShortcutRunner for Slow {
            fn vk_for_char(&self, _c: char) -> Option<u8> {
                None
            }
            fn send_keys(&self, _v: &[u8]) -> Result<(), ActionError> {
                Ok(())
            }
            fn open_url(&self, _u: &str) -> Result<(), ActionError> {
                Ok(())
            }
            fn open_app(&self, _a: &str) -> Result<(), ActionError> {
                std::thread::sleep(std::time::Duration::from_millis(300));
                Ok(())
            }
            fn run_command(&self, _l: &str) -> Result<(), ActionError> {
                Ok(())
            }
            fn lock(&self) -> Result<(), ActionError> {
                Ok(())
            }
        }
        let app = |id: &str| Shortcut {
            id: id.into(),
            label: id.into(),
            kind: ShortcutKind::App,
            target: "x".into(),
            icon: String::new(),
        };
        let shortcuts = Arc::new(ShortcutsHandler::new(
            vec![app("a"), app("b")],
            std::sync::Arc::new(Slow),
        ));
        let h = CompanionHandler::new(CoverSignal::new())
            .with_router(Arc::new(Router::new(vec![shortcuts])))
            .with_max_in_flight(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        h.handle(
            msg("action", json!({"kind": "shortcut", "id": "a"})),
            tx.clone(),
        );
        h.handle(
            msg("action", json!({"kind": "shortcut", "id": "b"})),
            tx.clone(),
        );
        async fn next(rx: &mut tokio::sync::mpsc::Receiver<Outgoing>) -> Message {
            let got = tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv()).await;
            match got.unwrap().unwrap() {
                Outgoing::Json(m) => m,
                _ => panic!("a JSON reply"),
            }
        }
        let first = next(&mut rx).await;
        assert_eq!(
            (first.data["id"].clone(), first.data["error"].clone()),
            (json!("b"), json!("too soon")),
            "the refused one is answered at once"
        );
        let second = next(&mut rx).await;
        assert_eq!(second.data["id"], json!("a"));
        assert_eq!(second.data["ok"], json!(true));
        // the permit is back: another one is accepted
        h.handle(msg("action", json!({"kind": "shortcut", "id": "b"})), tx);
        assert_eq!(next(&mut rx).await.data["ok"], json!(true));
    }

    #[tokio::test]
    async fn an_alert_a_kind_nobody_knows_or_a_malformed_action_gets_no_reply() {
        // Unknown kinds are ignored, as PROTOCOL.md says of anything unknown, router or not.
        let h = CompanionHandler::new(CoverSignal::new())
            .with_router(Arc::new(Router::new(Vec::new())));
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        h.handle(
            msg("action", json!({"kind": "alert", "id": "dismiss"})),
            tx.clone(),
        );
        h.handle(
            msg("action", json!({"kind": "teleport", "id": "x"})),
            tx.clone(),
        );
        h.handle(msg("action", json!({"kind": 3})), tx);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_known_kind_nothing_here_handles_is_not_supported() {
        let h = CompanionHandler::new(CoverSignal::new())
            .with_router(Arc::new(Router::new(Vec::new())));
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        h.handle(
            msg("action", json!({"kind": "github", "id": "pr:r0:1"})),
            tx,
        );
        let got = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let Outgoing::Json(reply) = got else {
            panic!("a JSON reply")
        };
        assert_eq!(reply.data["error"], json!("not supported"));
    }

    #[test]
    fn other_messages_are_ignored() {
        let h = CompanionHandler::new(CoverSignal::new());
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        h.handle(msg("surprise", json!({})), tx);
        assert!(rx.try_recv().is_err());
    }
}
