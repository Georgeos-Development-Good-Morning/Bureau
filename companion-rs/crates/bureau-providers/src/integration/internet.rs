//! The internet connection: the `internet` feed and the speed test the board may ask for. Off
//! unless `[internet] enabled = true`: it contacts hosts outside the network every few seconds.

use std::sync::Arc;
use std::time::Duration;

use bureau_core::actions::{ActionError, ActionKind};
use bureau_core::config::Config;
use bureau_core::feed::{FeedSpec, Refresher, spec};
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;

use super::{Integration, Outside, Report};
use crate::dispatch::{Acting, ActionHandler};
use crate::internet::{InternetFeed, InternetMonitor, speed_test};
use crate::lane::Lane;
use crate::web::{Clock, Service, WebGet};

const NAME: &str = "Internet";
/// The only thing the board can ask for here.
const SPEEDTEST: &str = "speedtest";
/// The whole test: past its own transfers' limits only when something hangs.
const TEST_LIMIT: Duration = Duration::from_secs(120);

pub struct InternetIntegration {
    handler: Arc<InternetHandler>,
}

impl InternetIntegration {
    /// On when the section asks for it.
    pub fn report(cfg: &Config, _outside: &Outside) -> Report {
        let mut warnings = Vec::new();
        let report = if cfg.internet(&mut warnings).enabled {
            Report::on(
                NAME,
                vec![
                    "connects to 1.1.1.1 (or 8.8.8.8) every 5 s; nothing is sent".into(),
                    "speed test (speed.cloudflare.com) only when asked on the board".into(),
                ],
            )
        } else {
            Report::not_configured(NAME, "[internet] enabled = true turns it on")
        };
        report.with_warnings(warnings)
    }

    pub fn open(cfg: &Config, outside: &Outside) -> (Report, Option<Self>) {
        let report = Self::report(cfg, outside);
        report.log_warnings();
        if !report.is_on() {
            return (report, None);
        }
        let doors = outside
            .internet
            .reach()
            .and_then(|reach| Ok((reach, outside.internet.web(Service::Speedtest)?)));
        let (reach, (web, clock)) = match doors {
            Ok(doors) => doors,
            Err(why) => return (report.failed(why), None),
        };
        let monitor = Arc::new(InternetMonitor::new(
            reach,
            outside.os.counters.clone(),
            clock.clone(),
            outside.dir.join("internet-usage.json"),
        ));
        let handler = Arc::new(InternetHandler {
            monitor,
            web,
            clock,
            refresher: Refresher::new(),
            lane: Lane::default(),
            warnings: WarnBudget::default(),
        });
        (report, Some(Self { handler }))
    }
}

impl Integration for InternetIntegration {
    fn feeds(&self) -> Vec<(FeedSpec, Refresher)> {
        let monitor = self.handler.monitor.clone();
        vec![(
            spec(move || Box::new(InternetFeed::new(monitor.clone()))),
            self.handler.refresher.clone(),
        )]
    }

    fn handler(&self) -> Option<Arc<dyn ActionHandler>> {
        Some(self.handler.clone())
    }
}

/// `internet` actions: `speedtest` alone. The answer "ok" means it started; the result comes in
/// a later `internet` message. One at a time, and not again within a minute ("too soon").
pub struct InternetHandler {
    monitor: Arc<InternetMonitor>,
    web: Arc<dyn WebGet>,
    clock: Arc<dyn Clock>,
    refresher: Refresher,
    lane: Lane,
    warnings: WarnBudget,
}

impl InternetHandler {
    fn start(&self, id: &str) -> Result<(), ActionError> {
        if id != SPEEDTEST {
            self.warnings.warn(format_args!(
                "board asked for unknown internet action {}",
                printable(id, 32)
            ));
            return Err(ActionError::new("unknown id"));
        }
        if !self.monitor.start_test() {
            return Err(ActionError::new("too soon"));
        }
        // Only a test that hung past its limit still holds the lane here.
        let permit = match self.lane.enter(&self.warnings) {
            Ok(permit) => permit,
            Err(e) => {
                self.monitor.finish_test(None);
                return Err(e);
            }
        };
        let (web, clock) = (self.web.clone(), self.clock.clone());
        let (monitor, refresher) = (self.monitor.clone(), self.refresher.clone());
        tokio::spawn(async move {
            let measured = permit.run(TEST_LIMIT, move || {
                speed_test(&*web, &*clock).map_err(|why| {
                    tracing::info!("speed test failed: {why}");
                    ActionError::new("failed")
                })
            });
            monitor.finish_test(measured.await.ok());
            refresher.refresh();
        });
        self.refresher.refresh(); // "running", now
        Ok(())
    }
}

impl ActionHandler for InternetHandler {
    fn kind(&self) -> ActionKind {
        ActionKind::Internet
    }

    fn act<'a>(&'a self, id: &'a str) -> Acting<'a> {
        Box::pin(async move { self.start(id) })
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{act, caps, no_key, outside, silent};
    use super::super::{Internet, State};
    use super::*;
    use crate::internet::Reach;
    use bureau_core::config::parse;
    use std::path::Path;

    struct Up;
    impl Reach for Up {
        fn connect(&self) -> Option<Duration> {
            Some(Duration::from_millis(9))
        }
    }

    fn online<'a>() -> Internet<'a> {
        Internet::offline()
            .with_web(|_| silent())
            .with_reach(|| Ok(Arc::new(Up) as Arc<dyn Reach>))
    }

    fn open(text: &str, dir: &Path, internet: Internet) -> (Report, Option<InternetIntegration>) {
        InternetIntegration::open(&parse(text).unwrap(), &outside(dir, &no_key, internet))
    }

    #[test]
    fn it_is_off_until_asked_for_and_needs_its_doors() {
        let dir = tempfile::tempdir().unwrap();
        for off in [
            "",
            "[internet]\nenabled = false\n",
            "[internet]\nenabled = 1\n",
        ] {
            let (report, none) = open(off, dir.path(), online());
            assert_eq!(report.state, State::NotConfigured, "{off}");
            assert!(none.is_none());
        }
        let on = "[internet]\nenabled = true\n";
        let (report, none) = open(on, dir.path(), Internet::offline());
        assert_eq!(report.state, State::Unavailable);
        assert!(none.is_none());
        let (report, some) = open(on, dir.path(), online());
        assert!(report.is_on());
        let i = some.unwrap();
        assert_eq!(caps(&i), ["internet"]);
        assert_eq!(i.handler().unwrap().kind(), ActionKind::Internet);
    }

    #[tokio::test]
    async fn only_a_speed_test_can_be_asked_for_and_not_twice_in_a_row() {
        let dir = tempfile::tempdir().unwrap();
        let (_, i) = open("[internet]\nenabled = true\n", dir.path(), online());
        let h = i.unwrap().handler().unwrap();
        for id in ["", "SPEEDTEST", "https://example.com"] {
            assert_eq!(act(&*h, id).await, Err(ActionError::new("unknown id")));
        }
        assert_eq!(act(&*h, "speedtest").await, Ok(()), "started");
        assert_eq!(
            act(&*h, "speedtest").await,
            Err(ActionError::new("too soon"))
        );
    }
}
