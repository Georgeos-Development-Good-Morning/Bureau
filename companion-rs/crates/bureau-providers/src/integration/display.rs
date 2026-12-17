//! The monitor: the board is told when this computer's goes off, so it can go dark with it; no
//! actions. Nothing to configure here: the board's "Sleep with the computer" switch decides.

use std::sync::Arc;

use bureau_core::config::Config;
use bureau_core::feed::{FeedSpec, Refresher, spec};

use super::{Integration, Outside, Report};
use crate::display::{Display, DisplayFeed};

const NAME: &str = "Monitor";

pub struct DisplayIntegration {
    display: Arc<dyn Display>,
}

impl DisplayIntegration {
    /// On wherever the OS says whether its monitor is on.
    pub fn report(_cfg: &Config, outside: &Outside) -> Report {
        if outside.os.display.is_none() {
            return Report::unavailable(NAME, "not supported on this OS yet");
        }
        Report::on(
            NAME,
            vec!["the board hears when it turns off (Sleep with the computer)".into()],
        )
    }

    pub fn open(cfg: &Config, outside: &Outside) -> (Report, Option<Self>) {
        let display = outside.os.display.clone();
        (
            Self::report(cfg, outside),
            display.map(|display| Self { display }),
        )
    }
}

impl Integration for DisplayIntegration {
    fn feeds(&self) -> Vec<(FeedSpec, Refresher)> {
        let display = self.display.clone();
        vec![(
            spec(move || Box::new(DisplayFeed::new(display.clone()))),
            Refresher::new(),
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{caps, no_key, outside};
    use super::super::{Internet, State};
    use super::*;
    use std::path::Path;

    struct On;
    impl Display for On {
        fn on(&self) -> Option<bool> {
            Some(true)
        }
    }

    #[test]
    fn it_is_on_wherever_the_os_knows_its_monitor() {
        let cfg = bureau_core::config::parse("").unwrap();
        let mut o = outside(Path::new("."), &no_key, Internet::offline());
        let (report, none) = DisplayIntegration::open(&cfg, &o);
        assert_eq!(report.state, State::Unavailable);
        assert!(none.is_none());
        o.os.display = Some(Arc::new(On));
        let (report, some) = DisplayIntegration::open(&cfg, &o);
        assert!(report.is_on());
        assert_eq!(caps(&some.unwrap()), ["display"]);
    }
}
