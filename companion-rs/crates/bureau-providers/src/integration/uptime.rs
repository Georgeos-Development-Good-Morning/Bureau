//! Uptime: the Agenda tab's website checks (`[[sites]]`), sent as `uptime`; no actions.

use std::sync::Arc;

use bureau_core::config::Config;
use bureau_core::feed::{FeedSpec, Refresher, spec};

use super::{Integration, Outside, Report};
use crate::uptime::{Uptime, UptimeFeed};

const NAME: &str = "Uptime";

pub struct UptimeIntegration {
    source: Arc<Uptime>,
}

impl UptimeIntegration {
    /// On with a site to check: how many.
    pub fn report(cfg: &Config, _outside: &Outside) -> Report {
        let mut notes = Vec::new();
        let n = cfg.sites(&mut notes).len();
        let report = if n > 0 {
            Report::on(
                NAME,
                vec![format!("{n} website{}", if n == 1 { "" } else { "s" })],
            )
        } else if notes.is_empty() {
            Report::not_configured(NAME, "not configured ([[sites]] in config.toml)")
        } else {
            Report::unavailable(NAME, "no usable site (see the warning)")
        };
        report.with_warnings(notes)
    }

    /// Absent when there are no sites (no HTTPS client is built then).
    pub fn open(cfg: &Config, outside: &Outside) -> (Report, Option<Self>) {
        let report = Self::report(cfg, outside);
        report.log_warnings();
        if !report.is_on() {
            return (report, None);
        }
        let sites = cfg.sites(&mut Vec::new());
        match outside.internet.probe() {
            Ok(probe) => {
                let source = Arc::new(Uptime::new(sites, probe));
                (report, Some(Self { source }))
            }
            Err(why) => (report.failed(why), None),
        }
    }
}

impl Integration for UptimeIntegration {
    fn feeds(&self) -> Vec<(FeedSpec, Refresher)> {
        let source = self.source.clone();
        vec![(
            spec(move || Box::new(UptimeFeed::new(source.clone()))),
            Refresher::new(),
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::super::Internet;
    use super::super::testing::{caps, no_key, outside};
    use super::*;
    use crate::uptime::{Outcome, Probe, State};
    use bureau_core::config::parse;
    use serde_json::json;
    use std::cell::Cell;
    use std::path::Path;

    struct Always;

    impl Probe for Always {
        fn probe_all(&self, urls: &[String], _: std::time::Duration) -> Vec<Outcome> {
            vec![
                Outcome {
                    state: State::Up,
                    ms: 7
                };
                urls.len()
            ]
        }
    }

    fn open(text: &str) -> (Option<UptimeIntegration>, bool) {
        let cfg = parse(text).unwrap();
        let built = Cell::new(false);
        let internet = Internet::offline().with_probe(|| {
            built.set(true);
            Ok(Arc::new(Always) as Arc<dyn Probe>)
        });
        let (report, got) =
            UptimeIntegration::open(&cfg, &outside(Path::new("."), &no_key, internet));
        assert_eq!(report.is_on(), got.is_some(), "{report:?}");
        (got, built.get())
    }

    #[test]
    fn uptime_needs_sites_and_builds_nothing_without_them() {
        let (none, built) = open("");
        assert!(none.is_none() && !built);
        let (none, built) = open("[[sites]]\nname = \"no url\"\n");
        assert!(
            none.is_none() && !built,
            "an entry without a url is left out"
        );
        let (some, built) = open("[[sites]]\nurl = \"https://example.com\"\n");
        assert!(built);
        let some = some.unwrap();
        assert_eq!(caps(&some), ["uptime"]);
        use bureau_core::feed::Feed;
        let payload = UptimeFeed::new(some.source.clone())
            .round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::Value::Object(payload),
            json!({"sites": [{"name": "example.com", "up": true, "state": "up", "ms": 7}]})
        );
        let cfg = parse("[[sites]]\nurl = \"https://example.com\"\n").unwrap();
        assert!(
            UptimeIntegration::open(&cfg, &outside(Path::new("."), &no_key, Internet::offline()))
                .1
                .is_none(),
            "no client: no checks, no crash"
        );
    }

    #[test]
    fn the_report_counts_the_sites_or_says_why_there_are_none() {
        let report = |text: &str| {
            UptimeIntegration::report(
                &parse(text).unwrap(),
                &outside(Path::new("."), &no_key, Internet::offline()),
            )
        };
        assert_eq!(
            report(""),
            Report::not_configured("Uptime", "not configured ([[sites]] in config.toml)")
        );
        let two = report(
            "[[sites]]\nurl = \"https://a.example\"\n[[sites]]\nurl = \"https://b.example\"\n",
        );
        assert_eq!(two.lines, ["2 websites"]);
        let bad = report("[[sites]]\nname = \"no url\"\n");
        assert_eq!(bad.state, super::super::State::Unavailable, "{bad:?}");
        assert_eq!(bad.warnings.len(), 1);
    }
}
