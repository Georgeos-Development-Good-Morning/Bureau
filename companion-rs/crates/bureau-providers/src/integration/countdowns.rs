//! Countdowns: the Agenda tab's dates (`[countdowns]`: calendar feeds and dates written in
//! config.toml), sent as `countdowns`; no actions.
//!
//! Built once: the calendars' last copies and their retry timers outlive a session.

use std::sync::Arc;

use bureau_core::config::Config;
use bureau_core::feed::{FeedSpec, Refresher, spec};

use super::{Integration, Outside};
use crate::countdowns::{CountdownConfig, Countdowns, CountdownsFeed};
use crate::web::{Clock, SystemClock, WebError, WebGet};

pub struct CountdownsIntegration {
    source: Arc<Countdowns>,
}

impl CountdownsIntegration {
    /// None when there is no calendar address and no date. Only a calendar address asks for the
    /// calendars' door; without one (or when it can't be made) the dates still count.
    pub fn open(cfg: &Config, outside: &Outside) -> Option<Self> {
        let mut notes = Vec::new();
        let mut config = CountdownConfig::from_table(&cfg.rest, &mut notes);
        super::log_notes(notes);
        if config.urls.is_empty() && config.events.is_empty() {
            return None;
        }
        let offline = || {
            (
                Arc::new(NoWeb) as Arc<dyn WebGet>,
                Arc::new(SystemClock::new()) as Arc<dyn Clock>,
            )
        };
        let (web, clock) = if config.urls.is_empty() {
            offline()
        } else {
            match outside.internet.calendars() {
                Ok(p) => p,
                Err(why) => {
                    // The dates written in config.toml need no network and still count.
                    tracing::warn!("the calendar feeds are off: {why}");
                    config.urls.clear();
                    if config.events.is_empty() {
                        return None;
                    }
                    offline()
                }
            }
        };
        Some(Self {
            source: Arc::new(Countdowns::new(config, web, clock)),
        })
    }
}

impl Integration for CountdownsIntegration {
    fn feeds(&self) -> Vec<(FeedSpec, Refresher)> {
        let source = self.source.clone();
        vec![(
            spec(move || Box::new(CountdownsFeed::new(source.clone()))),
            Refresher::new(),
        )]
    }
}

/// The web for a countdowns list with no calendar address: never asked.
struct NoWeb;

impl WebGet for NoWeb {
    fn get(
        &self,
        _url: &str,
        _headers: &[(&str, &str)],
        _max_bytes: usize,
        _timeout: std::time::Duration,
    ) -> Result<Vec<u8>, WebError> {
        Err(WebError::Failed("no web door here".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Internet;
    use super::super::testing::{caps, no_key, outside, silent};
    use super::*;
    use bureau_core::config::parse;
    use std::cell::Cell;
    use std::path::Path;

    /// (the integration, whether the calendars' door was made)
    fn open(text: &str) -> (Option<CountdownsIntegration>, bool) {
        let cfg = parse(text).unwrap();
        let built = Cell::new(false);
        let internet = Internet::offline().with_calendars(|| {
            built.set(true);
            silent()
        });
        let got = CountdownsIntegration::open(&cfg, &outside(Path::new("."), &no_key, internet));
        (got, built.get())
    }

    const DATES: &str = "[countdowns]\ndays = 2000000\n[[countdowns.events]]\ntitle = \"Launch\"\ndate = 2999-12-15\n";

    #[test]
    fn countdowns_need_a_feed_or_a_date_and_a_client_only_for_a_feed() {
        let (none, built) = open("");
        assert!(none.is_none() && !built);
        let (none, built) = open("[countdowns]\ndays = 30\n");
        assert!(none.is_none() && !built, "nothing to count down to");
        let (none, _) = open("[[countdowns.events]]\ntitle = \"x\"\n");
        assert!(none.is_none(), "an event without a date is left out");
        let (dates, built) = open(DATES);
        assert!(!built, "dates need no network");
        let dates = dates.unwrap();
        assert_eq!(caps(&dates), ["countdowns"]);
        let (feed, built) = open("[countdowns]\nurls = [\"https://x/a.ics\"]\n");
        assert!(feed.is_some() && built);
        use bureau_core::feed::Feed;
        let mut f = CountdownsFeed::new(dates.source.clone());
        let p = f.read().unwrap().unwrap();
        let event = &p["events"][0];
        assert_eq!(
            (event["title"].as_str(), event["date"].as_str()),
            (Some("Launch"), Some("2999-12-15"))
        );
    }

    #[test]
    fn without_a_client_the_feeds_are_off_but_the_dates_still_count() {
        let open_offline = |text: &str| {
            CountdownsIntegration::open(
                &parse(text).unwrap(),
                &outside(Path::new("."), &no_key, Internet::offline()),
            )
        };
        assert!(
            open_offline("[countdowns]\nurls = [\"https://x\"]\n").is_none(),
            "no HTTPS client: no calendar feeds, no crash"
        );
        let kept = open_offline(
            "[countdowns]\ndays = 2000000\nurls = [\"https://x\"]\n\
             [[countdowns.events]]\ntitle = \"Launch\"\ndate = 2999-12-15\n",
        );
        let kept = kept.expect("the dates are still counted down to");
        assert_eq!(caps(&kept), ["countdowns"]);
    }
}
