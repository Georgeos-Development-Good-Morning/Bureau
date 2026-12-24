//! Whether this computer's monitor is on, so that the board can go dark with it (`display`).

use std::sync::Arc;
use std::time::Duration;

use bureau_core::feed::{Feed, Payload, Policy, Reading, Round};

/// The OS's word on the monitor.
pub trait Display: Send + Sync {
    /// None until it is known. The first call may start listening; none blocks.
    fn on(&self) -> Option<bool>;
}

/// Windows' console display state: 0 off, 1 on, 2 dimmed (about to turn off, still showing).
pub fn is_on(state: u32) -> Option<bool> {
    match state {
        0 => Some(false),
        1 | 2 => Some(true),
        _ => None,
    }
}

/// Sends `display` when the monitor turns on or off, and once at the start of a session.
pub struct DisplayFeed {
    display: Arc<dyn Display>,
}

impl DisplayFeed {
    pub fn new(display: Arc<dyn Display>) -> Self {
        Self { display }
    }
}

impl Feed for DisplayFeed {
    fn name(&self) -> &'static str {
        "display"
    }

    fn label(&self) -> &'static str {
        "Display"
    }

    fn policy(&self) -> Policy {
        Policy::new(Duration::from_secs(1)) // reads one number kept by the OS's callback
    }

    fn capabilities(&self) -> Vec<&'static str> {
        vec!["display"]
    }

    fn round(&mut self, _round: &Round) -> Result<Reading, String> {
        Ok(Reading::of(self.display.on().map(|on| {
            let mut data = Payload::new();
            data.insert("on".into(), on.into());
            data
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Fake(Mutex<Option<bool>>);
    impl Display for Fake {
        fn on(&self) -> Option<bool> {
            *self.0.lock().unwrap()
        }
    }

    #[test]
    fn a_dimmed_monitor_is_on_and_an_unknown_state_says_nothing() {
        assert_eq!(
            [0, 1, 2, 3].map(is_on),
            [Some(false), Some(true), Some(true), None]
        );
    }

    #[test]
    fn nothing_is_sent_until_the_state_is_known() {
        let fake = Arc::new(Fake(Mutex::new(None)));
        let mut feed = DisplayFeed::new(fake.clone());
        assert_eq!(
            feed.round(&bureau_core::feed::Round::default())
                .map(|r| r.message),
            Ok(None)
        );
        *fake.0.lock().unwrap() = Some(false);
        let sent = feed
            .round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::Value::Object(sent),
            serde_json::json!({"on": false})
        );
    }
}
