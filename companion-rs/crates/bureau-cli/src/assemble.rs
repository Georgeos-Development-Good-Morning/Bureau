//! What a session is made of: the feeds, and what to do with what the board sends.
//!
//! The OS's stats sources (opened once by the caller, shared), the media provider and the
//! album-cover signal outlive any one session; each session gets feeds built over them.

use std::path::Path;
use std::sync::Arc;

use bureau_core::board_info::DiagWriter;
use bureau_core::config::Config;
use bureau_core::cover::CoverSignal;
use bureau_core::feed::{FeedSet, spec};
use bureau_core::session::Extras;
use bureau_core::shortcuts::{Shortcut, config_message, shortcuts};
use bureau_core::throttle::WarnBudget;
use bureau_providers::dispatch::Dispatcher;
use bureau_providers::handler::CompanionHandler;
use bureau_providers::lights::{Lights, LightsFeed};
use bureau_providers::shortcut::ShortcutRunner;
use bureau_providers::{
    MediaFeed, MediaProvider, MediaState, StatsFeed, system_media, system_shortcuts,
};

pub struct Parts {
    pub feeds: FeedSet,
    pub extras: Extras,
    /// Capabilities that no feed gives (`shortcuts`: the runner, not a feed).
    pub extra_caps: Vec<&'static str>,
}

pub struct Assembly {
    stats: Option<StatsFeed>,
    media: Option<Arc<dyn MediaProvider>>,
    signal: CoverSignal,
    state: MediaState,
    /// The `[[shortcuts]]` of config.toml: the only things the board can ask to start.
    shortcuts: Vec<Shortcut>,
    runner: Option<Arc<dyn ShortcutRunner>>,
    /// The `[[lights]]` of config.toml that this build can reach; None when there are none, so
    /// no `lights` capability is advertised. Built once: its sockets and what it has heard from
    /// the lights outlive a session.
    lights: Option<Arc<Lights>>,
    /// Built once: its rate limiter and stuck-worker gates must outlive a session, or a board
    /// that reconnects after each burst would get fresh allowances. Only the media refresher
    /// (tied to a session's feeds) is swapped in by `parts`.
    dispatcher: Option<Arc<Dispatcher>>,
    /// Log budgets for what the board can provoke: made once, like the dispatcher, so a new
    /// session does not start with a full allowance. One for the handler, one for the session.
    handler_warnings: Arc<WarnBudget>,
    bad_messages: Arc<WarnBudget>,
    /// Keeps the board's last `diag` in `board-diag.json` (`bureau board-info` reads it). One for
    /// the life of the program, so its "not again within 30 s" memory spans reconnects.
    diag: Arc<DiagWriter>,
}

impl Assembly {
    /// `dir` is the config folder (`board-diag.json` goes there).
    pub fn new(stats: Option<StatsFeed>, cfg: &Config, dir: &Path) -> Self {
        Self::with_parts(stats, cfg, dir, system_media(), system_shortcuts())
    }

    fn with_parts(
        stats: Option<StatsFeed>,
        cfg: &Config,
        dir: &Path,
        media: Option<Arc<dyn MediaProvider>>,
        runner: Option<Arc<dyn ShortcutRunner>>,
    ) -> Self {
        let state = MediaState::default();
        let shortcuts = shortcuts(cfg);
        let (configs, skipped) = bureau_core::lights::lights(&cfg.rest);
        for why in skipped {
            tracing::warn!("{why}");
        }
        let lights = Some(Arc::new(Lights::system(configs))).filter(|l| !l.is_empty());
        let dispatcher = match (&runner, &lights) {
            (None, None) => None,
            (None, Some(lights)) => Some(Dispatcher::for_lights(lights.clone())),
            (Some(runner), lights) => {
                let d = Dispatcher::new(
                    shortcuts.clone(),
                    runner.clone(),
                    media.clone(),
                    state.clone(),
                    None,
                );
                Some(match lights {
                    Some(l) => d.with_lights(l.clone()),
                    None => d,
                })
            }
        }
        .map(Arc::new);
        Self {
            stats,
            media,
            signal: CoverSignal::new(),
            state,
            shortcuts,
            runner,
            lights,
            dispatcher,
            handler_warnings: Arc::default(),
            bad_messages: Arc::default(),
            diag: Arc::new(DiagWriter::new(dir)),
        }
    }

    pub fn has_stats(&self) -> bool {
        self.stats.is_some()
    }

    pub fn set_stats(&mut self, stats: Option<StatsFeed>) {
        self.stats = stats;
    }

    /// Feeds and handler for one session.
    pub fn parts(&self) -> Parts {
        let mut specs = Vec::new();
        if let Some(stats) = &self.stats {
            let stats = stats.clone();
            specs.push(spec(move || Box::new(stats.clone())));
        }
        if let Some(media) = &self.media {
            let (media, signal, state) = (media.clone(), self.signal.clone(), self.state.clone());
            specs.push(spec(move || {
                Box::new(MediaFeed::new(media.clone(), signal.clone(), state.clone()))
            }));
        }
        if let Some(lights) = &self.lights {
            let lights = lights.clone();
            specs.push(spec(move || Box::new(LightsFeed::new(lights.clone()))));
        }
        let feeds = FeedSet::new(specs);
        let diag = self.diag.clone();
        let mut handler = CompanionHandler::new(self.signal.clone())
            .with_warnings(self.handler_warnings.clone())
            .with_diag_sink(Box::new(move |clean| diag.record(clean)));
        let (mut config, mut extra_caps) = (None, Vec::new());
        if let Some(runner) = &self.runner {
            // Python advertised `shortcuts` whenever the runner existed, whatever the list held.
            extra_caps = runner.capabilities();
            config = Some(config_message(&self.shortcuts));
        }
        if let Some(dispatcher) = &self.dispatcher {
            dispatcher.set_refresher(feeds.refresher("media"));
            dispatcher.set_lights_refresher(feeds.refresher("lights"));
            handler = handler.with_dispatcher(dispatcher.clone());
        }
        Parts {
            feeds,
            extras: Extras::new(config, Arc::new(handler))
                .with_bad_messages(self.bad_messages.clone()),
            extra_caps,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bureau_core::config::parse;
    use bureau_core::feed::Outgoing;
    use bureau_core::session::BoardHandler;
    use bureau_providers::shortcut::tests_support::NoopRunner;
    use serde_json::json;

    fn assembly() -> Assembly {
        assembly_in(Path::new("."))
    }

    fn assembly_in(dir: &Path) -> Assembly {
        let cfg = parse("[[shortcuts]]\nid = \"a\"\nkind = \"lock\"\n").unwrap();
        Assembly::with_parts(None, &cfg, dir, None, Some(Arc::new(NoopRunner)))
    }

    async fn tap(handler: &Arc<dyn BoardHandler>) -> serde_json::Value {
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let data = json!({"kind": "shortcut", "id": "a"});
        handler.handle(
            bureau_core::protocol::Message::new("action", data.as_object().unwrap().clone()),
            tx,
        );
        match tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Outgoing::Json(m) => serde_json::Value::Object(m.data),
            _ => panic!("a JSON reply"),
        }
    }

    #[tokio::test]
    async fn two_sessions_share_the_limiter() {
        let asm = assembly();
        let (first, second) = (asm.parts(), asm.parts());
        assert_eq!(tap(&first.extras.handler).await["ok"], json!(true));
        // a new session straight after: the same shortcut is still "too soon"
        assert_eq!(
            tap(&second.extras.handler).await["error"],
            json!("too soon")
        );
    }

    #[test]
    fn what_the_board_reports_is_kept_for_board_info() {
        let dir = tempfile::tempdir().unwrap();
        let asm = assembly_in(dir.path());
        let (tx, _rx) = tokio::sync::mpsc::channel(2);
        let data =
            json!({"firmware": "0.3.17", "reset_reason": "power-on", "rssi": -61, "junk": 1});
        asm.parts().extras.handler.handle(
            bureau_core::protocol::Message::new("diag", data.as_object().unwrap().clone()),
            tx,
        );
        let saved =
            bureau_core::board_info::read(&bureau_core::board_info::diag_path(dir.path())).unwrap();
        assert_eq!(saved["firmware"], json!("0.3.17"));
        assert_eq!(saved["rssi"], json!(-61));
        assert!(saved.contains_key("received_at"));
        assert!(
            !saved.contains_key("junk"),
            "only the known fields are kept"
        );
    }

    #[test]
    fn every_session_gets_the_same_log_budgets() {
        let asm = assembly();
        let (first, second) = (asm.parts(), asm.parts());
        assert!(Arc::ptr_eq(
            &first.extras.bad_messages,
            &second.extras.bad_messages
        ));
        assert!(Arc::ptr_eq(&first.extras.bad_messages, &asm.bad_messages));
    }

    #[test]
    fn every_session_gets_the_one_dispatcher() {
        let asm = assembly();
        let before = Arc::strong_count(asm.dispatcher.as_ref().unwrap());
        let parts = [asm.parts(), asm.parts()];
        assert_eq!(
            Arc::strong_count(asm.dispatcher.as_ref().unwrap()),
            before + 2,
            "each handler holds the same one"
        );
        drop(parts);
    }

    fn with_config(text: &str, runner: Option<Arc<dyn ShortcutRunner>>) -> Assembly {
        let cfg = parse(text).unwrap();
        Assembly::with_parts(None, &cfg, Path::new("."), None, runner)
    }

    const DESK: &str = "[[lights]]
id = \"desk\"
kind = \"govee\"
ip = \"127.0.0.1\"
";

    #[test]
    fn lights_are_advertised_only_when_some_are_configured() {
        let caps = |text: &str| with_config(text, None).parts().feeds.capabilities();
        assert_eq!(caps(DESK), ["lights"]);
        assert!(caps("").is_empty());
        // Apple Home is refused by this build, a light with no settings too: nothing to show.
        let apple = "[[lights]]
id = \"bed\"
kind = \"apple\"
shortcut = \"Bed\"
";
        assert!(caps(apple).is_empty());
        assert!(
            caps(
                "[[lights]]
id = \"x\"
kind = \"govee\"
"
            )
            .is_empty()
        );
    }

    async fn light_reply(asm: &Assembly, id: &str) -> serde_json::Value {
        let handler = asm.parts().extras.handler;
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let data = json!({"kind": "light", "id": id});
        handler.handle(
            bureau_core::protocol::Message::new("action", data.as_object().unwrap().clone()),
            tx,
        );
        match tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Outgoing::Json(m) => serde_json::Value::Object(m.data),
            _ => panic!("a JSON reply"),
        }
    }

    #[tokio::test]
    async fn a_light_action_reaches_the_lights_even_with_no_shortcut_runner() {
        let asm = with_config(DESK, None);
        let r = light_reply(&asm, "nope:on").await;
        assert_eq!(
            (r["kind"].clone(), r["error"].clone()),
            (json!("light"), json!("unknown id"))
        );
        // With a runner too: the same.
        let asm = with_config(DESK, Some(Arc::new(NoopRunner)));
        assert_eq!(
            light_reply(&asm, "nope:on").await["error"],
            json!("unknown id")
        );
    }

    #[tokio::test]
    async fn without_lights_a_light_action_is_not_supported() {
        let asm = with_config("", Some(Arc::new(NoopRunner)));
        assert_eq!(
            light_reply(&asm, "desk:on").await["error"],
            json!("not supported")
        );
    }
}
