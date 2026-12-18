//! Stats: this computer's readings through the OS's own counters, sent as `stats`; no actions.
//!
//! The counters are opened once by the Runtime, off the async threads and within a time limit
//! (a wedged driver must not hold up the rest), so this integration is made from what that
//! opening gave rather than from config.

use bureau_core::feed::{FeedSpec, Refresher, spec};

use super::Integration;
use crate::stats::StatsFeed;

pub struct StatsIntegration {
    feed: StatsFeed,
}

impl StatsIntegration {
    /// Over the opened counters (shared by every session and every restart of the feed).
    pub fn new(feed: StatsFeed) -> Self {
        Self { feed }
    }
}

impl Integration for StatsIntegration {
    fn feeds(&self) -> Vec<(FeedSpec, Refresher)> {
        let feed = self.feed.clone();
        vec![(spec(move || Box::new(feed.clone())), Refresher::new())]
    }
}
