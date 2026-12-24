//! The lights that turn a colour when an agent session needs you:
//! orange when a session starts needing you, red when the current session's usage reaches
//! `usage_alert_pct`, for a few seconds, then back to their own colour. The flash runs on its own
//! thread so nothing else waits for it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bureau_core::claude_tracker::Alerts;

use crate::lights::{ALERT_HOLD, ALERT_RGB, Lights, USAGE_RGB};

/// The lights turn red at most this often, however many sessions ask.
pub const ALERT_GAP: Duration = Duration::from_secs(20);

#[derive(Default)]
struct Pending {
    /// The usage alert waits its turn (a flash on, or `ALERT_GAP` since the last one) rather than
    /// being dropped: it comes once per 5-hour window.
    usage: bool,
    last: Option<Instant>,
}

pub struct FlashLights {
    lights: Arc<Lights>,
    ids: Vec<String>,
    usage_pct: u32,
    pending: Mutex<Pending>,
    busy: Arc<AtomicBool>,
    hold: Duration,
    sleep: Arc<dyn Fn(Duration) + Send + Sync>,
}

impl FlashLights {
    /// None when no `flash_lights` are configured or there are no lights at all. Starts the
    /// lights (listening for them, polling them): a flash comes board or no board, and a light
    /// whose state was never heard can't be put back, so it would never flash. Starting is
    /// idempotent: the lights feed starts them again when a board signs in.
    pub fn new(lights: Option<Arc<Lights>>, ids: Vec<String>, usage_pct: u32) -> Option<Arc<Self>> {
        let lights = lights.filter(|l| !l.is_empty())?;
        if ids.is_empty() {
            return None;
        }
        lights.start();
        Some(Arc::new(Self {
            lights,
            ids,
            usage_pct,
            pending: Mutex::default(),
            busy: Arc::default(),
            hold: ALERT_HOLD,
            sleep: Arc::new(std::thread::sleep),
        }))
    }

    /// One poll's alerts (`Claude::poll`, board or no board): what to do with them, now
    /// (Python's `_light_alert`).
    pub fn alert(&self, alerts: &Alerts) {
        let now = Instant::now();
        let (rgb, why) = {
            let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            p.usage = p.usage || alerts.usage;
            if self.busy.load(Ordering::Acquire) {
                return;
            }
            let gap_over = p.last.is_none_or(|t| now.duration_since(t) >= ALERT_GAP);
            let chosen = if p.usage && gap_over {
                p.usage = false;
                (
                    USAGE_RGB,
                    format!("the current session is at {} %", self.usage_pct),
                )
            } else if !alerts.sessions.is_empty() && gap_over {
                (ALERT_RGB, "an agent session needs you".to_string())
            } else {
                return;
            };
            p.last = Some(now);
            chosen
        };
        if self.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let (lights, ids, busy, hold, sleep) = (
            self.lights.clone(),
            self.ids.clone(),
            self.busy.clone(),
            self.hold,
            self.sleep.clone(),
        );
        let spawned = std::thread::Builder::new()
            .name("light-alert".into())
            .spawn(move || {
                let done = lights.alert(&ids, rgb, hold, &*sleep);
                busy.store(false, Ordering::Release);
                // Only ids from the user's own config.toml.
                tracing::info!(
                    "lights {} changed colour: {why}",
                    if done.is_empty() {
                        "(none could)".to_string()
                    } else {
                        done.join(", ")
                    }
                );
            });
        if spawned.is_err() {
            self.busy.store(false, Ordering::Release);
        }
    }
}

#[cfg(test)]
impl FlashLights {
    /// For tests: holds the colour for no time at all.
    pub(crate) fn without_hold(mut self: Arc<Self>) -> Arc<Self> {
        let f = Arc::get_mut(&mut self).expect("not shared yet");
        f.sleep = Arc::new(|_| {});
        self
    }

    /// For tests: waits for the flash on, if any, to end.
    pub(crate) fn settle(&self) {
        for _ in 0..200 {
            if !self.busy.load(Ordering::Acquire) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the flash never ended");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::govee::{Hue, Status};
    use crate::light_reading::Description;
    use crate::lights::LightKind;
    use bureau_core::actions::ActionError;
    use bureau_core::lights::{LightConfig, Request, Tap};

    /// Knows every light's colour; remembers the colours it was told to show.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<(u8, u8, u8)>>);
    impl LightKind for Recorder {
        fn kind(&self) -> &'static str {
            "govee"
        }
        fn describe(&self, _c: &LightConfig, _now: Instant) -> Description {
            Description::default()
        }
        fn tap(&self, _c: &LightConfig, r: &Request) -> Result<(), ActionError> {
            if let Some(Tap::Rgb(r, g, b)) = r.tap {
                self.0.lock().unwrap().push((r, g, b));
            }
            Ok(())
        }
        fn restorable(&self, _c: &LightConfig, _now: Instant) -> Option<Status> {
            Some(Status {
                on: true,
                brightness: 100,
                hue: Some(Hue::Color(9, 9, 9)),
            })
        }
    }

    fn flash() -> (Arc<FlashLights>, Arc<Recorder>) {
        let kind = Arc::new(Recorder::default());
        let cfg = LightConfig {
            id: "desk".into(),
            name: "Desk".into(),
            kind: "govee".into(),
            ip: "10.0.0.5".into(),
            ..LightConfig::default()
        };
        let lights = Arc::new(Lights::new(vec![cfg], vec![kind.clone()]));
        let f = FlashLights::new(Some(lights), vec!["desk".into()], 90)
            .unwrap()
            .without_hold();
        (f, kind)
    }

    fn settle(f: &FlashLights) {
        f.settle();
    }

    fn need() -> Alerts {
        Alerts {
            sessions: vec![(
                "1e98f4c7".into(),
                bureau_core::claude_tracker::State::Permission,
            )],
            usage: false,
        }
    }

    fn usage() -> Alerts {
        Alerts {
            usage: true,
            ..Alerts::default()
        }
    }

    #[test]
    fn a_session_needing_you_flashes_orange_then_goes_back() {
        let (f, kind) = flash();
        f.alert(&need());
        settle(&f);
        assert_eq!(*kind.0.lock().unwrap(), [ALERT_RGB, (9, 9, 9)]);
    }

    #[test]
    fn alerts_come_at_most_every_twenty_seconds() {
        let (f, kind) = flash();
        f.alert(&need());
        settle(&f);
        f.alert(&need());
        settle(&f);
        assert_eq!(
            kind.0.lock().unwrap().len(),
            2,
            "the second one was held back"
        );
    }

    #[test]
    fn the_usage_alert_is_red_and_waits_for_its_turn_instead_of_being_dropped() {
        let (f, kind) = flash();
        f.busy.store(true, Ordering::Release); // a flash is on
        f.alert(&usage());
        assert!(kind.0.lock().unwrap().is_empty());
        f.busy.store(false, Ordering::Release);
        f.alert(&Alerts::default()); // the next round: it goes now
        settle(&f);
        assert_eq!(kind.0.lock().unwrap()[0], USAGE_RGB);
        f.alert(&Alerts::default());
        settle(&f);
        assert_eq!(kind.0.lock().unwrap().len(), 2, "once");
    }

    #[test]
    fn usage_alerts_keep_the_gap_too_and_wait_for_it() {
        let (f, kind) = flash();
        f.alert(&usage());
        settle(&f);
        assert_eq!(kind.0.lock().unwrap().len(), 2);
        f.alert(&usage()); // another one right away: held back, not dropped
        settle(&f);
        assert_eq!(kind.0.lock().unwrap().len(), 2, "no second flash");
        assert!(f.pending.lock().unwrap().usage, "still waiting");
        // and an agent alert is held back by the usage one as well
        f.alert(&need());
        settle(&f);
        assert_eq!(kind.0.lock().unwrap().len(), 2);
        // the gap over: it goes
        f.pending.lock().unwrap().last = Some(Instant::now() - ALERT_GAP);
        f.alert(&Alerts::default());
        settle(&f);
        assert_eq!(kind.0.lock().unwrap().len(), 4);
        assert_eq!(kind.0.lock().unwrap()[2], USAGE_RGB);
    }

    #[test]
    fn without_lights_or_ids_there_is_nothing_to_flash() {
        assert!(FlashLights::new(None, vec!["desk".into()], 90).is_none());
        let kind = Arc::new(Recorder::default());
        let lights = Arc::new(Lights::new(vec![], vec![kind]));
        assert!(FlashLights::new(Some(lights), vec!["desk".into()], 90).is_none());
    }
}
