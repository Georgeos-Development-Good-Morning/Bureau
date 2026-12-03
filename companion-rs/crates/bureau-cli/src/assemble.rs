//! What a session is made of: the feeds, and what to do with what the board sends.
//!
//! The OS's stats sources (opened once by the caller, shared), the media provider and the
//! album-cover signal outlive any one session; each session gets feeds built over them.

use std::sync::Arc;

use bureau_core::cover::CoverSignal;
use bureau_core::feed::{FeedSet, spec};
use bureau_core::session::Extras;
use bureau_providers::handler::CompanionHandler;
use bureau_providers::{MediaFeed, MediaProvider, MediaState, StatsFeed, system_media};

pub struct Parts {
    pub feeds: FeedSet,
    pub extras: Extras,
}

pub struct Assembly {
    stats: Option<StatsFeed>,
    media: Option<Arc<dyn MediaProvider>>,
    signal: CoverSignal,
    state: MediaState,
}

impl Assembly {
    pub fn new(stats: Option<StatsFeed>) -> Self {
        Self {
            stats,
            media: system_media(),
            signal: CoverSignal::new(),
            state: MediaState::default(),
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
        Parts {
            feeds: FeedSet::new(specs),
            extras: Extras {
                config: None,
                handler: Arc::new(CompanionHandler::new(self.signal.clone())),
            },
        }
    }
}
