//! Carrying out what the board asked for, and the answer it gets back (app.py `_act`): a router
//! from an action's kind to the handler its integration registered.
//!
//! The router knows no kind of action. Each handler (`integration::*`) looks the board's id up
//! in the companion's own config or state, refuses an id it doesn't know, and has its own
//! throttle and lanes (`crate::lane`). A kind with no handler (nothing configured for it, or
//! nothing on this OS to do it with) is "not supported".

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use bureau_core::actions::{ActionError, ActionKind, ActionRequest, action_result};
use bureau_core::protocol::Message;
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;

/// What carrying an action out comes to.
pub type Acting<'a> = Pin<Box<dyn Future<Output = Result<(), ActionError>> + Send + 'a>>;

/// What an integration does with the actions of its kind. `id` is what the board sent: only
/// ever a name to look up, never run, opened or written as it is.
pub trait ActionHandler: Send + Sync + 'static {
    fn kind(&self) -> ActionKind;
    fn act<'a>(&'a self, id: &'a str) -> Acting<'a>;
}

pub struct Router {
    handlers: Vec<Arc<dyn ActionHandler>>,
    warnings: WarnBudget,
}

impl Router {
    /// One handler per kind; should two claim the same kind, the first is used.
    pub fn new(handlers: Vec<Arc<dyn ActionHandler>>) -> Self {
        let mut kept: Vec<Arc<dyn ActionHandler>> = Vec::new();
        for h in handlers {
            if kept.iter().any(|k| k.kind() == h.kind()) {
                tracing::warn!(
                    "two handlers for {} actions: using the first",
                    h.kind().as_str()
                );
            } else {
                kept.push(h);
            }
        }
        Self {
            handlers: kept,
            warnings: WarnBudget::default(),
        }
    }

    /// Whether actions of `kind` have a handler.
    pub fn handles(&self, kind: ActionKind) -> bool {
        self.handler(kind).is_some()
    }

    fn handler(&self, kind: ActionKind) -> Option<&Arc<dyn ActionHandler>> {
        self.handlers.iter().find(|h| h.kind() == kind)
    }

    /// The `action_result` to send (None for an id the board never sends).
    pub async fn handle(&self, req: ActionRequest) -> Option<Message> {
        let outcome = match self.handler(req.kind) {
            Some(h) => h.act(&req.id).await,
            None => Err(ActionError::new("not supported")),
        };
        if let Err(e) = &outcome {
            self.warnings.warn(format_args!(
                "{} action {} failed: {}",
                req.kind.as_str(),
                printable(&req.id, 32),
                e
            ));
        }
        action_result(&req, outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    struct Echo {
        kind: ActionKind,
        seen: Mutex<Vec<String>>,
    }

    impl ActionHandler for Echo {
        fn kind(&self) -> ActionKind {
            self.kind
        }
        fn act<'a>(&'a self, id: &'a str) -> Acting<'a> {
            Box::pin(async move {
                self.seen.lock().unwrap().push(id.to_string());
                if id == "known" {
                    Ok(())
                } else {
                    Err(ActionError::new("unknown id"))
                }
            })
        }
    }

    fn echo(kind: ActionKind) -> Arc<Echo> {
        Arc::new(Echo {
            kind,
            seen: Mutex::default(),
        })
    }

    fn req(kind: ActionKind, id: &str) -> ActionRequest {
        ActionRequest {
            kind,
            id: id.into(),
        }
    }

    fn result(m: Option<Message>) -> serde_json::Value {
        serde_json::Value::Object(m.expect("a result").data)
    }

    #[tokio::test]
    async fn each_kind_goes_to_its_own_handler() {
        let (lights, media) = (echo(ActionKind::Light), echo(ActionKind::Media));
        let r = Router::new(vec![lights.clone(), media.clone()]);
        let got = result(r.handle(req(ActionKind::Light, "known")).await);
        assert_eq!(got, json!({"id": "known", "kind": "light", "ok": true}));
        let got = result(r.handle(req(ActionKind::Media, "nope")).await);
        assert_eq!(
            (got["kind"].clone(), got["error"].clone()),
            (json!("media"), json!("unknown id")),
            "the handler's own refusal"
        );
        assert_eq!(*lights.seen.lock().unwrap(), ["known"]);
        assert_eq!(*media.seen.lock().unwrap(), ["nope"]);
    }

    #[tokio::test]
    async fn a_kind_without_a_handler_is_not_supported() {
        let r = Router::new(vec![echo(ActionKind::Light)]);
        for kind in [
            ActionKind::Media,
            ActionKind::Shortcut,
            ActionKind::Agent,
            ActionKind::Github,
        ] {
            assert!(!r.handles(kind));
            let got = result(r.handle(req(kind, "known")).await);
            assert_eq!(
                (got["ok"].clone(), got["error"].clone()),
                (json!(false), json!("not supported")),
                "{kind:?}"
            );
        }
        let none = Router::new(Vec::new());
        assert_eq!(
            result(none.handle(req(ActionKind::Light, "x")).await)["error"],
            json!("not supported")
        );
    }

    #[tokio::test]
    async fn the_first_handler_of_a_kind_wins_and_long_ids_get_no_answer() {
        let (first, second) = (echo(ActionKind::Agent), echo(ActionKind::Agent));
        let r = Router::new(vec![first.clone(), second.clone()]);
        let _ = r.handle(req(ActionKind::Agent, "known")).await;
        assert_eq!(first.seen.lock().unwrap().len(), 1);
        assert!(second.seen.lock().unwrap().is_empty());
        let long = "x".repeat(bureau_core::actions::RESULT_ID_MAX + 1);
        assert!(r.handle(req(ActionKind::Agent, &long)).await.is_none());
    }
}
