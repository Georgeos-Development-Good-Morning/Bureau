//! What a session is made of: the feeds, and what to do with what the board sends.
//!
//! The OS's stats sources (opened once by the caller, shared), the media provider and the
//! album-cover signal outlive any one session; each session gets feeds built over them.

use std::path::Path;
use std::sync::Arc;

use bureau_core::board_info::DiagWriter;
use bureau_core::claude_tracker::NoFocus;
use bureau_core::claude_tracker::{AlertSink, Claude, ClaudeConfig, ClaudeFeed, Focus};
use bureau_core::config::Config;
use bureau_core::cover::CoverSignal;
use bureau_core::feed::{FeedSet, spec};
use bureau_core::session::Extras;
use bureau_core::shortcuts::{Shortcut, config_message, shortcuts};
use bureau_core::throttle::WarnBudget;
use bureau_providers::dispatch::Dispatcher;
use bureau_providers::flash::FlashLights;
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
    /// The Claude tracker (`[claude] enabled = true`): its sessions are kept across sessions of
    /// the board, and "Show on PC" looks them up here. None: no `claude` capability.
    claude: Option<Arc<Claude>>,
    /// The `flash_lights` that turn a colour when a session needs you.
    flash: Option<Arc<FlashLights>>,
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
        Self::with_parts(
            stats,
            cfg,
            dir,
            system_media(),
            system_shortcuts(),
            Arc::new(NoFocus),
        )
    }

    fn with_parts(
        stats: Option<StatsFeed>,
        cfg: &Config,
        dir: &Path,
        media: Option<Arc<dyn MediaProvider>>,
        runner: Option<Arc<dyn ShortcutRunner>>,
        focus: Arc<dyn Focus>,
    ) -> Self {
        let state = MediaState::default();
        let shortcuts = shortcuts(cfg);
        let (configs, skipped) = bureau_core::lights::lights(&cfg.rest);
        for why in skipped {
            tracing::warn!("{why}");
        }
        let lights = Some(Arc::new(Lights::system(configs))).filter(|l| !l.is_empty());
        let claude_cfg = ClaudeConfig::from_config(&cfg.rest, dir);
        let flash = FlashLights::new(
            lights.clone(),
            claude_cfg.flash_lights.clone(),
            claude_cfg.usage_alert_pct,
        );
        let claude = claude_cfg.enabled.then(|| {
            let claude = Arc::new(Claude::new(claude_cfg, focus));
            claude.start(); // the hooks start writing from now on
            claude
        });
        let dispatcher = match (&runner, &lights, &claude) {
            (None, None, None) => None,
            (runner, lights, claude) => {
                let mut d = match runner {
                    Some(runner) => Dispatcher::new(
                        shortcuts.clone(),
                        runner.clone(),
                        media.clone(),
                        state.clone(),
                        None,
                    ),
                    None => Dispatcher::without_shortcuts(),
                };
                if let Some(l) = lights {
                    d = d.with_lights(l.clone());
                }
                if let Some(c) = claude {
                    d = d.with_claude(c.clone());
                }
                Some(d)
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
            claude,
            flash,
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
        if let Some(claude) = &self.claude {
            let (claude, flash) = (claude.clone(), self.flash.clone());
            specs.push(spec(move || {
                let sink: Option<AlertSink> = flash.clone().map(|f| {
                    Arc::new(move |alerts: &[(String, _)], usage: bool| f.alert(alerts, usage))
                        as AlertSink
                });
                Box::new(ClaudeFeed::new(claude.clone(), sink))
            }));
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
    use bureau_core::claude_tracker::NoFocus;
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
        Assembly::with_parts(
            None,
            &cfg,
            dir,
            None,
            Some(Arc::new(NoopRunner)),
            Arc::new(NoFocus),
        )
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
        Assembly::with_parts(None, &cfg, Path::new("."), None, runner, Arc::new(NoFocus))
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

    const CLAUDE_ON: &str = "[claude]
enabled = true
";

    fn claude_assembly(dir: &Path, text: &str) -> Assembly {
        let cfg = parse(text).unwrap();
        Assembly::with_parts(None, &cfg, dir, None, None, Arc::new(NoFocus))
    }

    async fn agent_reply(asm: &Assembly, id: &str) -> serde_json::Value {
        let handler = asm.parts().extras.handler;
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let data = json!({"kind": "agent", "id": id});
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

    #[test]
    fn claude_is_advertised_only_when_enabled_and_makes_its_spool() {
        let dir = tempfile::tempdir().unwrap();
        let off = claude_assembly(dir.path(), "");
        assert!(off.parts().feeds.capabilities().is_empty());
        assert!(!dir.path().join("claude-spool").exists());
        let on = claude_assembly(dir.path(), CLAUDE_ON);
        assert_eq!(on.parts().feeds.capabilities(), ["claude"]);
        assert!(
            dir.path().join("claude-spool").is_dir(),
            "the hooks can write from now on"
        );
        let not_true = claude_assembly(
            dir.path(),
            "[claude]
enabled = 1
",
        );
        assert!(not_true.parts().feeds.capabilities().is_empty());
    }

    #[tokio::test]
    async fn an_agent_action_names_only_sessions_the_hooks_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let asm = claude_assembly(dir.path(), CLAUDE_ON);
        // no runner on this assembly: the agent action still has its dispatcher
        let r = agent_reply(&asm, "show:../../x").await;
        assert_eq!(
            (r["kind"].clone(), r["error"].clone()),
            (json!("agent"), json!("unknown id"))
        );
        let r = agent_reply(&asm, "show:deadbeef").await;
        assert_eq!(r["error"], json!("unknown id"), "well formed, but nobody's");
    }

    #[tokio::test]
    async fn without_claude_enabled_an_agent_action_is_unknown_too() {
        let asm = with_config("", Some(Arc::new(NoopRunner)));
        assert_eq!(
            agent_reply(&asm, "show:deadbeef").await["error"],
            json!("unknown id")
        );
    }
}
