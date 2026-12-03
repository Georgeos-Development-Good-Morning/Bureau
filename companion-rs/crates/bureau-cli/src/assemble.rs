//! What a session is made of: the feeds, and what to do with what the board sends.
//!
//! The OS's stats sources (opened once by the caller, shared), the media provider and the
//! album-cover signal outlive any one session; each session gets feeds built over them.

use std::sync::Arc;

use bureau_core::config::Config;
use bureau_core::cover::CoverSignal;
use bureau_core::feed::{FeedSet, spec};
use bureau_core::session::Extras;
use bureau_core::shortcuts::{Shortcut, config_message, shortcuts};
use bureau_providers::dispatch::Dispatcher;
use bureau_providers::handler::CompanionHandler;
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
}

impl Assembly {
    pub fn new(stats: Option<StatsFeed>, cfg: &Config) -> Self {
        Self {
            stats,
            media: system_media(),
            signal: CoverSignal::new(),
            state: MediaState::default(),
            shortcuts: shortcuts(cfg),
            runner: system_shortcuts(),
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
        let feeds = FeedSet::new(specs);
        let mut handler = CompanionHandler::new(self.signal.clone());
        let (mut config, mut extra_caps) = (None, Vec::new());
        if let Some(runner) = &self.runner {
            // Python advertised `shortcuts` whenever the runner existed, whatever the list held.
            extra_caps = runner.capabilities();
            config = Some(config_message(&self.shortcuts));
            let dispatcher = Dispatcher::new(
                self.shortcuts.clone(),
                runner.clone(),
                self.media.clone(),
                self.state.clone(),
                feeds.refresher("media"),
            );
            handler = handler.with_dispatcher(Arc::new(dispatcher));
        }
        Parts {
            feeds,
            extras: Extras {
                config,
                handler: Arc::new(handler),
            },
            extra_caps,
        }
    }
}
