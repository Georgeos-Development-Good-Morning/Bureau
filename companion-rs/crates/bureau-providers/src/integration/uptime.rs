//! Uptime: the Agenda tab's website checks (`[[sites]]`), sent as `uptime`; no actions.

use std::sync::Arc;

use bureau_core::config::Config;
use bureau_core::feed::{FeedSpec, Refresher, spec};

use super::{Integration, Outside};
use crate::uptime::{Uptime, UptimeFeed};

pub struct UptimeIntegration {
    source: Arc<Uptime>,
}

impl UptimeIntegration {
    /// None when there are no sites (no HTTPS client is built then).
    pub fn open(cfg: &Config, outside: &Outside) -> Option<Self> {
        let mut notes = Vec::new();
        let sites = cfg.sites(&mut notes);
        super::log_notes(notes);
        if sites.is_empty() {
            return None;
        }
        match outside.internet.probe() {
            Ok(probe) => Some(Self {
                source: Arc::new(Uptime::new(sites, probe)),
            }),
            Err(why) => {
                tracing::warn!("the uptime checks are off: {why}");
                None
            }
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
        let got = UptimeIntegration::open(&cfg, &outside(Path::new("."), &no_key, internet));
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
            .read()
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::Value::Object(payload),
            json!({"sites": [{"name": "example.com", "up": true, "state": "up", "ms": 7}]})
        );
        let cfg = parse("[[sites]]\nurl = \"https://example.com\"\n").unwrap();
        assert!(
            UptimeIntegration::open(&cfg, &outside(Path::new("."), &no_key, Internet::offline()))
                .is_none(),
            "no client: no checks, no crash"
        );
    }
}
