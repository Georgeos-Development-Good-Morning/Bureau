//! Countdowns: the Agenda tab's dates (`[countdowns]`: calendar feeds and dates written in
//! config.toml), sent as `countdowns`; no actions.
//!
//! Built once: the calendars' last copies and their retry timers outlive a session.

use std::sync::Arc;

use bureau_core::config::Config;
use bureau_core::feed::{FeedSpec, Refresher, spec};

use super::{Integration, Outside, Report};
use crate::countdowns::{CountdownConfig, Countdowns, CountdownsFeed};
use crate::web::{Clock, SystemClock, WebError, WebGet};

const NAME: &str = "Countdowns";

pub struct CountdownsIntegration {
    source: Arc<Countdowns>,
}

impl CountdownsIntegration {
    /// On with a calendar feed or a date: how many of each (never a calendar's address, which
    /// is private).
    pub fn report(cfg: &Config, _outside: &Outside) -> Report {
        let mut notes = Vec::new();
        let config = cfg.countdowns(&mut notes);
        Self::report_of(cfg, &config, notes)
    }

    /// What `[countdowns]` (read once) says.
    fn report_of(cfg: &Config, config: &CountdownConfig, notes: Vec<String>) -> Report {
        let report = if !config.urls.is_empty() || !config.events.is_empty() {
            Report::on(NAME, vec![counted(config.urls.len(), config.events.len())])
        } else if cfg.has_section("countdowns") {
            Report::unavailable(
                NAME,
                "nothing to count down to: no calendar feed and no date",
            )
        } else {
            Report::not_configured(NAME, "not configured ([countdowns] in config.toml)")
        };
        report.with_warnings(notes)
    }

    /// Absent when there is no calendar address and no date. Only a calendar address asks for
    /// the calendars' door; without one (or when it can't be made) the dates still count.
    pub fn open(cfg: &Config, outside: &Outside) -> (Report, Option<Self>) {
        let mut notes = Vec::new();
        let mut config = cfg.countdowns(&mut notes);
        let mut report = Self::report_of(cfg, &config, notes);
        report.log_warnings();
        if !report.is_on() {
            return (report, None);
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
                    config.urls.clear();
                    if config.events.is_empty() {
                        return (report.failed(format!("no calendar feed: {why}")), None);
                    }
                    tracing::warn!("the calendar feeds are off: {why}");
                    report.lines = vec![format!(
                        "{}; the calendar feeds are off: {why}",
                        counted(0, config.events.len())
                    )];
                    offline()
                }
            }
        };
        let source = Arc::new(Countdowns::new(config, web, clock));
        (report, Some(Self { source }))
    }
}

/// "2 calendar feeds, 1 date".
fn counted(feeds: usize, dates: usize) -> String {
    let s = |n: usize| if n == 1 { "" } else { "s" };
    format!(
        "{feeds} calendar feed{}, {dates} date{}",
        s(feeds),
        s(dates)
    )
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
        let (report, got) =
            CountdownsIntegration::open(&cfg, &outside(Path::new("."), &no_key, internet));
        assert_eq!(report.is_on(), got.is_some(), "{report:?}");
        (got, built.get())
    }

    const DATES: &str = "[countdowns]\ndays = 2000000\n[[countdowns.events]]\ntitle = \"Launch\"\ndate = 2999-12-15\n";

    /// What the section reader says reaches the report (`bureau doctor` shows it), and an address
    /// that is not one is never quoted.
    #[test]
    fn what_the_reader_leaves_out_is_in_the_report() {
        let cfg = parse("[countdowns]\nurls = [\"https://c.example/SECRET.ics\", 5]\nevents = 3\n")
            .unwrap();
        let report = CountdownsIntegration::report(
            &cfg,
            &outside(Path::new("."), &no_key, Internet::offline()),
        );
        assert!(report.is_on(), "the good address counts");
        assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
        assert!(report.warnings.iter().all(|w| !w.contains("SECRET")));
    }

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
        let p = f
            .round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap()
            .unwrap();
        let event = &p["events"][0];
        assert_eq!(
            (event["title"].as_str(), event["date"].as_str()),
            (Some("Launch"), Some("2999-12-15"))
        );
    }

    /// How many feeds and dates, never a calendar's address; a list with nothing in it says so.
    #[test]
    fn the_report_counts_feeds_and_dates_and_never_shows_an_address() {
        let report = |text: &str| {
            CountdownsIntegration::report(
                &parse(text).unwrap(),
                &outside(Path::new("."), &no_key, Internet::offline()),
            )
        };
        assert_eq!(
            report(""),
            Report::not_configured("Countdowns", "not configured ([countdowns] in config.toml)")
        );
        let empty = report("[countdowns]\ndays = 30\n");
        assert_eq!(empty.state, super::super::State::Unavailable);
        let both = report(
            &format!("{DATES}[[countdowns.events]]\ntitle = \"B\"\ndate = 2999-12-16\n").replace(
                "days = 2000000",
                "days = 2000000\nurls = [\"https://private.example/SECRET.ics\"]",
            ),
        );
        assert_eq!(both.lines, ["1 calendar feed, 2 dates"]);
        assert!(!format!("{both:?}").contains("SECRET"));
        // No door for the feeds: the dates alone, and why.
        let (r, kept) = CountdownsIntegration::open(
            &parse(&DATES.replace("days = 2000000", "days = 2000000\nurls = [\"https://x\"]"))
                .unwrap(),
            &outside(Path::new("."), &no_key, Internet::offline()),
        );
        assert!(kept.is_some());
        assert_eq!(
            r.lines,
            ["0 calendar feeds, 1 date; the calendar feeds are off: offline"]
        );
    }

    #[test]
    fn without_a_client_the_feeds_are_off_but_the_dates_still_count() {
        let open_offline = |text: &str| {
            CountdownsIntegration::open(
                &parse(text).unwrap(),
                &outside(Path::new("."), &no_key, Internet::offline()),
            )
            .1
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
