//! The lights: the `[[lights]]` of config.toml this build can reach, their groups and the board's
//! layout, their state (the `lights` feed) and the taps on them (`light` actions), including
//! `hide`/`show`, which write config.toml. Govee's cloud gives a light set up by device id its
//! scenes when a Govee API key exists.
//!
//! Every throttle on what the board can make the lights do is here, in `LightsHandler`: a
//! token bucket per light, one worker per entry (and one for layout changes), and the allowance
//! of config.toml writes. `Lights` keeps only what makes a change correct (its edit lock).

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bureau_core::actions::{ActionError, ActionKind};
use bureau_core::config::Config;
use bureau_core::feed::{FeedSpec, Refresher, spec};
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;
use governor::{DefaultDirectRateLimiter, DefaultKeyedRateLimiter, Quota};

use super::{Integration, Outside, Report, State};
use crate::dispatch::{Acting, ActionHandler};
use crate::govee_cloud::{GoveeCloud, SceneCloud};
use crate::lane::{ACTION_TIMEOUT, Lane};
use crate::lights::{Lights, LightsFeed};
use crate::web::Service;

/// Taps per light: this many in a burst, then this many a second. The firmware sends a
/// brightness only when the slider is released, so a person never meets it.
const LIGHT_BURST: u32 = 5;
const LIGHT_PER_SECOND: u32 = 10;

/// Writes of `hide`/`show` that really change config.toml: a burst of 16, then one a second.
const WRITE_BURST: u32 = 16;

/// A light's allowance of taps (governor's GCRA, one cell per light id).
fn light_quota() -> Quota {
    Quota::per_second(NonZeroU32::new(LIGHT_PER_SECOND).unwrap())
        .allow_burst(NonZeroU32::new(LIGHT_BURST).unwrap())
}

fn write_quota() -> Quota {
    Quota::per_second(NonZeroU32::MIN).allow_burst(NonZeroU32::new(WRITE_BURST).unwrap())
}

const NAME: &str = "Lights";

pub struct LightsIntegration {
    lights: Arc<Lights>,
    refresh: Refresher,
    handler: Arc<LightsHandler>,
}

impl LightsIntegration {
    /// Each configured light and how it is reached, or why it isn't used; on when one is
    /// usable. Nothing is sent and no Bluetooth is touched (no scan): `bureau doctor` must not
    /// wake lights or answer for the running companion. A scan's multicast route is said too.
    pub fn report(cfg: &Config, _outside: &Outside) -> Report {
        let (configs, skipped) = cfg.lights();
        if configs.is_empty() && skipped.is_empty() {
            return Report::not_configured(NAME, "none configured");
        }
        let (mut lines, mut usable, mut scanned) = (Vec::new(), false, false);
        for c in &configs {
            let mut c = c.clone();
            let how = match crate::lights::reach(&mut c) {
                Ok(how) => {
                    usable = true;
                    scanned |= c.kind == "govee" && c.ip.is_empty();
                    how
                }
                Err(why) => format!("not usable: {why}"),
            };
            lines.push(format!("{}: {how}", printable(&c.id, 32)));
        }
        if scanned {
            let mine = crate::govee::local_ipv4s();
            lines.push(format!(
                "the scan goes out from {}",
                if mine.is_empty() {
                    "no home-network address (nothing will be found)".into()
                } else {
                    mine.iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ));
            lines.push(
                "a VPN such as Tailscale can capture multicast: if a light stays unreachable, give it an ip in config.toml"
                    .into(),
            );
        }
        if lines.is_empty() {
            lines.push("none usable".into());
        }
        let state = if usable {
            State::On
        } else {
            State::Unavailable
        };
        Report::new(NAME, state, lines)
            .with_warnings(skipped.iter().map(|w| printable(w, 160)).collect())
    }

    /// Absent when no configured light is usable here (no `lights` capability then). Built
    /// once: the lights' sockets and what they have heard outlive a session.
    pub fn open(cfg: &Config, outside: &Outside) -> (Report, Option<Self>) {
        let report = Self::report(cfg, outside);
        report.log_warnings();
        if !report.is_on() {
            return (report, None);
        }
        let (configs, _) = cfg.lights();
        // Groups, order and hiding; config::parse already refused a bad layout, so the default
        // here (no groups) is only for a Config built some other way.
        let layout = bureau_core::light_layout::of_rest(&cfg.rest)
            .map_err(|why| tracing::warn!("{why}"))
            .ok();
        let lights = Lights::system_with_layout(
            configs,
            layout,
            bureau_core::light_layout::config_path(outside.dir),
            govee_cloud(cfg, outside),
        );
        match Self::of(Arc::new(lights)) {
            Some(lights) => (report, Some(lights)),
            None => (report.failed("no light is usable"), None),
        }
    }

    /// Over lights built some other way (other kinds, other ports); None when there are none.
    pub fn of(lights: Arc<Lights>) -> Option<Self> {
        if lights.is_empty() {
            return None;
        }
        let refresh = Refresher::new();
        Some(Self {
            handler: Arc::new(LightsHandler::new(lights.clone(), refresh.clone())),
            lights,
            refresh,
        })
    }

    /// The lights themselves (the Status page asks them their states; Claude's alerts flash them).
    pub fn lights(&self) -> Arc<Lights> {
        self.lights.clone()
    }
}

impl Integration for LightsIntegration {
    fn feeds(&self) -> Vec<(FeedSpec, Refresher)> {
        let lights = self.lights.clone();
        vec![(
            spec(move || Box::new(LightsFeed::new(lights.clone()))),
            self.refresh.clone(),
        )]
    }

    fn handler(&self) -> Option<Arc<dyn ActionHandler>> {
        Some(self.handler.clone())
    }
}

/// Govee's cloud, for the scenes of the lights: only when a Govee light is set up by device id
/// (an `ip` alone has nothing to ask Govee about) and a Govee API key exists (`govee-api-key` in
/// the keychain or `BUREAU_GOVEE_KEY`). The key is looked up only then, and goes nowhere but the
/// header of a request to Govee's own host (`Service::Govee`). None: no scenes, and no HTTPS
/// client is built.
pub fn govee_cloud(cfg: &Config, outside: &Outside) -> Option<Arc<dyn SceneCloud>> {
    let (configs, _skipped) = cfg.lights();
    if !configs
        .iter()
        .any(|c| c.kind == "govee" && !c.device.is_empty())
    {
        return None;
    }
    let key = (outside.secret)(bureau_core::secrets::GOVEE.name);
    if key.is_empty() {
        return None;
    }
    match outside.internet.web(Service::Govee) {
        Ok((web, _clock)) => Some(Arc::new(GoveeCloud::new(key, web))),
        Err(why) => {
            tracing::warn!("light scenes are off: {why}");
            None
        }
    }
}

/// `light` actions, `<entry id>:<verb>`: only the entry's id is looked up, in the configured
/// lights (`Lights::handle` refuses any other). Each light has a token bucket (a burst of 5, then
/// 10 a second): a flood of taps is "too soon" instead of a flood of packets on the home network.
/// One worker per configured entry (light or group) and one for layout changes (`hide`/`show`),
/// so a slow light (a Bluetooth tap takes seconds) never makes another one time out; a group's
/// fan-out to its members runs inside the group's worker and takes no other lane (a member is
/// never an entry of its own, so there is nothing to wait on). A group's id is one tap here but
/// fans out to up to 8 members. `hide`/`show` writes that happen have their own allowance (a
/// burst of 16, then one a second). The lights feed sends at once after every tap.
pub struct LightsHandler {
    lights: Arc<Lights>,
    /// One cell per configured light (an id the board makes up gets none).
    taps: DefaultKeyedRateLimiter<String>,
    writes: Arc<DefaultDirectRateLimiter>,
    layout_lane: Lane,
    unknown_lane: Lane,
    lanes: Mutex<HashMap<String, Lane>>,
    refresh: Refresher,
    limit: Duration,
    warnings: WarnBudget,
}

impl LightsHandler {
    pub fn new(lights: Arc<Lights>, refresh: Refresher) -> Self {
        Self {
            lights,
            taps: DefaultKeyedRateLimiter::keyed(light_quota()),
            writes: Arc::new(DefaultDirectRateLimiter::direct(write_quota())),
            layout_lane: Lane::default(),
            unknown_lane: Lane::default(),
            lanes: Mutex::default(),
            refresh,
            limit: ACTION_TIMEOUT,
            warnings: WarnBudget::default(),
        }
    }

    pub fn with_timeout(mut self, limit: Duration) -> Self {
        self.limit = limit;
        self
    }

    async fn run(&self, id: &str) -> Result<(), ActionError> {
        let light_id = id.split_once(':').map_or(id, |(light, _)| light);
        let configured = self.lights.knows(light_id);
        // Refused for lack of a token before the lane is asked (governor only consumes, so a tap
        // the lane then refuses has spent one: only while a worker is stuck, and a token is a
        // tenth of a second). A made-up id is never given a bucket.
        if configured && self.taps.check_key(&light_id.to_string()).is_err() {
            self.warnings.warn(format_args!(
                "too many taps for light {}",
                printable(light_id, 32)
            ));
            return Err(ActionError::new("too soon"));
        }
        let verb = id.split_once(':').map_or("", |(_, v)| v);
        let lane = if matches!(verb, "hide" | "show") {
            // Layout writes keep their own lane.
            self.layout_lane.clone()
        } else if configured {
            self.lanes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entry(light_id.to_string())
                .or_default()
                .clone()
        } else {
            // An id nobody configured is refused at once; it gets no lane of its own.
            self.unknown_lane.clone()
        };
        let permit = lane.enter(&self.warnings)?;
        let (lights, writes, action) = (self.lights.clone(), self.writes.clone(), id.to_string());
        let result = permit
            .run(self.limit, move || {
                lights.handle(&action, &|| writes.check().is_ok())
            })
            .await;
        self.refresh.refresh(); // send the new state straight away, even after a failure
        result
    }
}

impl ActionHandler for LightsHandler {
    fn kind(&self) -> ActionKind {
        ActionKind::Light
    }

    fn act<'a>(&'a self, id: &'a str) -> Acting<'a> {
        Box::pin(self.run(id))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Internet;
    use super::super::testing::{act, caps, every_key, no_key, outside, silent};
    use super::*;
    use bureau_core::config::parse;
    use bureau_core::lights::{LightConfig, Request};
    use std::cell::Cell;
    use std::path::Path;
    use std::time::Instant;

    const DESK: &str = "[[lights]]\nid = \"desk\"\nkind = \"govee\"\nip = \"127.0.0.1\"\n";
    const BY_DEVICE: &str = "[[lights]]\nid = \"desk\"\nkind = \"govee\"\ndevice = \"AA:BB\"\n";

    fn open(text: &str) -> Option<LightsIntegration> {
        let cfg = parse(text).unwrap();
        LightsIntegration::open(&cfg, &outside(Path::new("."), &no_key, Internet::offline())).1
    }

    fn report(text: &str) -> Report {
        let cfg = parse(text).unwrap();
        LightsIntegration::report(&cfg, &outside(Path::new("."), &no_key, Internet::offline()))
    }

    /// Each light by id, how this build reaches it or why it doesn't, by the companion's own
    /// rules (`lights::check` and the kinds' refusals): what `open` then builds.
    #[test]
    fn the_report_names_each_light_and_how_it_is_reached() {
        assert_eq!(
            report(""),
            Report::not_configured("Lights", "none configured")
        );
        let r = report(
            "[[lights]]\nid = \"tv\"\nkind = \"govee\"\nip = \"192.168.2.40\"\n\
             [[lights]]\nid = \"lamp\"\nkind = \"govee\"\nip = \"lamp.local\"\n\
             [[lights]]\nid = \"x\"\nkind = \"hue\"\n\
             [[lights]]\nid = \"a\"\nkind = \"apple\"\n\
             [[lights]]\nid = \"b\"\nkind = \"apple\"\nshortcut = \"Bed\"\n\
             [[lights]]\nid = \"s\"\nkind = \"govee-ble\"\naddress = \"a4:c1:38:12:34:56\"\n\
             [[lights]]\nid = \"t\"\nkind = \"govee-ble\"\naddress = \"A4:C1\"\n",
        );
        let ble = if cfg!(windows) {
            "s: Govee over Bluetooth at A4:C1:38:12:34:56"
        } else {
            "s: Govee over Bluetooth: not supported on this OS yet"
        };
        assert_eq!(r.state, State::On);
        assert_eq!(
            r.lines,
            [
                "tv: Govee at 192.168.2.40",
                "lamp: not usable: its ip is not an address",
                "x: not usable: its kind \"hue\" is not govee, govee-ble or apple",
                &format!("a: not usable: {}", bureau_core::lights::MISSING_SETTINGS),
                "b: not usable: Apple Home shortcuts aren't supported by this companion yet (macOS, M3)",
                ble,
                "t: not usable: its address is not a Bluetooth address (A4:C1:38:12:34:56)",
            ]
        );
        // The same verdicts as the lights `open` builds.
        let cfg = parse(&format!(
            "{DESK}[[lights]]\nid = \"b\"\nkind = \"apple\"\nshortcut = \"Bed\"\n"
        ))
        .unwrap();
        let (r, lights) =
            LightsIntegration::open(&cfg, &outside(Path::new("."), &no_key, Internet::offline()));
        assert_eq!(
            r.lines,
            [
                "desk: Govee at 127.0.0.1",
                "b: not usable: Apple Home shortcuts aren't supported by this companion yet (macOS, M3)"
            ]
        );
        assert_eq!(lights.unwrap().lights().ids(), ["desk"]);
    }

    /// Nothing usable: unavailable, with the reasons; an entry the reader left out is a warning.
    #[test]
    fn unusable_lights_are_unavailable_and_say_why() {
        let r = report("[[lights]]\nid = \"x\"\nkind = \"govee\"\n");
        assert_eq!(r.state, State::Unavailable);
        assert_eq!(
            r.lines,
            [format!(
                "x: not usable: {}",
                bureau_core::lights::MISSING_SETTINGS
            )]
        );
        let (r, none) = LightsIntegration::open(
            &parse("[[lights]]\nid = \"x\"\nkind = \"govee\"\n").unwrap(),
            &outside(Path::new("."), &no_key, Internet::offline()),
        );
        assert!(none.is_none() && r.state == State::Unavailable);
        let r = report("[[lights]]\nkind = \"govee\"\nip = \"10.0.0.2\"\n");
        assert_eq!(r.lines, ["none usable"]);
        assert_eq!(r.warnings.len(), 1, "{r:?}");
    }

    /// A light found by scanning: where the scan goes out from, and the multicast trap. Lights set
    /// up by address alone are never scanned for.
    #[test]
    fn a_scanned_light_explains_the_multicast_trap() {
        let r = report(BY_DEVICE);
        assert_eq!(r.lines[0], "desk: Govee, found by device id with a scan");
        assert!(r.lines[1].starts_with("the scan goes out from "), "{r:?}");
        assert!(r.lines[2].contains("Tailscale"), "{r:?}");
        assert_eq!(report(DESK).lines, ["desk: Govee at 127.0.0.1"]);
    }

    #[test]
    fn lights_are_there_only_when_some_are_usable() {
        let desk = open(DESK).unwrap();
        assert_eq!(caps(&desk), ["lights"]);
        assert_eq!(desk.handler().unwrap().kind(), ActionKind::Light);
        assert!(open("").is_none());
        // Apple Home is refused by this build, a light with no settings too: nothing to show.
        assert!(open("[[lights]]\nid = \"bed\"\nkind = \"apple\"\nshortcut = \"Bed\"\n").is_none());
        assert!(open("[[lights]]\nid = \"x\"\nkind = \"govee\"\n").is_none());
    }

    /// (whether there is a cloud, whether the key was looked up, whether the door was made).
    fn cloud_for(text: &str, key: &str) -> (bool, bool, bool) {
        let cfg = parse(text).unwrap();
        let (asked, built) = (Cell::new(false), Cell::new(false));
        let secret = |name: &str| {
            assert_eq!(name, "govee");
            asked.set(true);
            bureau_core::secrets::Token::new(key)
        };
        let internet = Internet::offline().with_web(|service| {
            assert_eq!(service, Service::Govee, "Govee's door is Govee's");
            built.set(true);
            silent()
        });
        let got = govee_cloud(&cfg, &outside(Path::new("."), &secret, internet));
        (got.is_some(), asked.get(), built.get())
    }

    #[test]
    fn the_cloud_is_made_for_a_light_set_up_by_device_id_with_a_key() {
        assert_eq!(cloud_for(BY_DEVICE, "k"), (true, true, true));
        // No key: asked, nothing built.
        assert_eq!(cloud_for(BY_DEVICE, ""), (false, true, false));
        // An ip alone has no device id to ask Govee about; Apple lights and no lights: the key is
        // never even read.
        for text in [
            "[[lights]]\nid = \"d\"\nkind = \"govee\"\nip = \"10.0.0.5\"\n",
            "[[lights]]\nid = \"b\"\nkind = \"apple\"\non = \"a\"\noff = \"b\"\n",
            "",
        ] {
            assert_eq!(cloud_for(text, "k"), (false, false, false), "{text}");
        }
        let cfg = parse(BY_DEVICE).unwrap();
        let no_client = govee_cloud(
            &cfg,
            &outside(Path::new("."), &every_key, Internet::offline()),
        );
        assert!(no_client.is_none(), "a failing HTTPS client: no scenes");
    }

    /// A kind of light that records what it was asked, and can be slow.
    #[derive(Default)]
    struct Bulb {
        taps: Mutex<Vec<String>>,
        slow: bool,
        /// Only this light is slow.
        slow_id: Option<&'static str>,
    }
    impl crate::lights::LightKind for Bulb {
        fn kind(&self) -> &'static str {
            "govee"
        }
        fn describe(
            &self,
            _c: &LightConfig,
            _now: Instant,
        ) -> serde_json::Map<String, serde_json::Value> {
            serde_json::Map::new()
        }
        fn tap(&self, c: &LightConfig, req: &Request) -> Result<(), ActionError> {
            if self.slow || self.slow_id == Some(c.id.as_str()) {
                std::thread::sleep(Duration::from_millis(400));
            }
            self.taps
                .lock()
                .unwrap()
                .push(format!("{} {:?}", c.id, req.tap));
            Ok(())
        }
    }

    fn cfg(id: &str) -> LightConfig {
        LightConfig {
            id: id.into(),
            name: id.into(),
            kind: "govee".into(),
            ..Default::default()
        }
    }

    fn with_bulb(bulb: Arc<Bulb>, ids: &[&str]) -> LightsHandler {
        let lights = Lights::new(ids.iter().map(|i| cfg(i)).collect(), vec![bulb]);
        LightsHandler::new(Arc::new(lights), Refresher::new())
            .with_timeout(Duration::from_millis(200))
    }

    #[tokio::test]
    async fn a_light_by_id_is_switched() {
        let bulb = Arc::new(Bulb::default());
        let h = with_bulb(bulb.clone(), &["desk"]);
        assert_eq!(act(&h, "desk:on").await, Ok(()));
        assert_eq!(*bulb.taps.lock().unwrap(), ["desk Some(On)"]);
    }

    #[tokio::test]
    async fn only_a_configured_light_id_is_acted_on() {
        let bulb = Arc::new(Bulb::default());
        let h = with_bulb(bulb.clone(), &["desk"]);
        for id in ["nope:on", "desk2:on", "../desk:on", ""] {
            assert_eq!(
                act(&h, id).await,
                Err(ActionError::new("unknown id")),
                "{id:?}"
            );
        }
        assert_eq!(act(&h, "desk:dance").await, Err(ActionError::new("failed")));
        assert!(bulb.taps.lock().unwrap().is_empty());
    }

    #[test]
    fn a_light_holds_a_burst_and_refills_ten_a_second() {
        let clock = governor::clock::FakeRelativeClock::default();
        let taps = governor::RateLimiter::hashmap_with_clock(light_quota(), clock.clone());
        let tap = || taps.check_key(&"desk").is_ok();
        for _ in 0..5 {
            assert!(tap());
        }
        assert!(!tap(), "burst spent");
        clock.advance(Duration::from_millis(50));
        assert!(!tap(), "half a token");
        clock.advance(Duration::from_millis(50));
        assert!(tap(), "one token after 100 ms");
        assert!(!tap());
        clock.advance(Duration::from_secs(60));
        let n = (0..20).filter(|_| tap()).count();
        assert_eq!(n, 5, "never more than the burst");
        assert!(taps.check_key(&"other").is_ok(), "each light has its own");
    }

    #[test]
    fn hide_and_show_writes_hold_a_burst_of_16_then_one_a_second() {
        let clock = governor::clock::FakeRelativeClock::default();
        let writes = governor::RateLimiter::direct_with_clock(write_quota(), clock.clone());
        assert_eq!((0..40).filter(|_| writes.check().is_ok()).count(), 16);
        clock.advance(Duration::from_millis(999));
        assert!(writes.check().is_err());
        clock.advance(Duration::from_millis(1));
        assert!(writes.check().is_ok(), "one a second");
        assert!(writes.check().is_err());
    }

    #[tokio::test]
    async fn a_flood_of_taps_on_one_light_is_too_soon() {
        let bulb = Arc::new(Bulb::default());
        let h = with_bulb(bulb.clone(), &["desk"]);
        let mut errors = Vec::new();
        for _ in 0..30 {
            errors.push(act(&h, "desk:bri:50").await.err());
        }
        assert!(errors[..5].iter().all(Option::is_none), "{errors:?}");
        assert!(
            errors.contains(&Some(ActionError::new("too soon"))),
            "{errors:?}"
        );
        assert!(bulb.taps.lock().unwrap().len() < 30);
        // Made-up ids are "unknown id", never "too soon", and get no bucket.
        for n in 0..30 {
            assert_eq!(
                act(&h, &format!("x{n}:on")).await,
                Err(ActionError::new("unknown id"))
            );
        }
        assert_eq!(h.taps.len(), 1);
    }

    #[tokio::test]
    async fn a_light_that_hangs_costs_one_worker_not_one_per_tap() {
        let bulb = Arc::new(Bulb {
            slow: true,
            ..Bulb::default()
        });
        let h = with_bulb(bulb.clone(), &["desk"]);
        assert_eq!(act(&h, "desk:on").await, Err(ActionError::new("timed out")));
        // The first worker is still asleep: the next tap is refused, nothing new is started.
        assert_eq!(
            act(&h, "desk:off").await,
            Err(ActionError::new("timed out"))
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(bulb.taps.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_slow_light_does_not_make_another_light_or_a_layout_change_time_out() {
        let bulb = Arc::new(Bulb {
            slow_id: Some("strip"),
            ..Bulb::default()
        });
        let h = Arc::new(with_bulb(bulb.clone(), &["strip", "desk"]));
        let slow = {
            let h = h.clone();
            tokio::spawn(async move { h.run("strip:on").await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(act(&*h, "desk:on").await, Ok(()));
        // a layout change has its own lane (it is refused for its own reasons, not as stuck)
        assert_ne!(
            act(&*h, "desk:hide").await,
            Err(ActionError::new("timed out"))
        );
        // the same light is still held by its own worker
        assert_eq!(
            act(&*h, "strip:off").await,
            Err(ActionError::new("timed out"))
        );
        let _ = slow.await;
    }

    #[tokio::test]
    async fn hide_and_show_go_through_the_handlers_write_allowance() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let ids: Vec<String> = (0..20).map(|n| format!("l{n}")).collect();
        let text: String = ids
            .iter()
            .map(|i| format!("[[lights]]\nid = \"{i}\"\nkind = \"govee\"\n"))
            .collect();
        std::fs::write(&path, &text).unwrap();
        let cfg = parse(&text).unwrap();
        let (configs, _) = cfg.lights();
        let layout = bureau_core::light_layout::of_rest(&cfg.rest).ok();
        let lights = Lights::with_layout(
            configs,
            vec![Arc::new(Bulb::default())],
            layout,
            Some(path.clone()),
        );
        let h = LightsHandler::new(Arc::new(lights), Refresher::new());
        let mut answers = Vec::new();
        for i in &ids {
            answers.push(act(&h, &format!("{i}:hide")).await);
        }
        // The exact allowance (16, then one a second) is pinned with a fake clock in
        // `hide_and_show_writes_hold_a_burst_of_16_then_one_a_second`. Here, on the real clock, a
        // loaded machine can take over a second for these writes and earn one more each second:
        // so only "the handler is held back by it" is checked.
        assert!(answers[..16].iter().all(Result::is_ok), "{answers:?}");
        let too_soon = Err(ActionError::new("too soon"));
        assert!(
            answers[16..].iter().all(|a| a.is_ok() || *a == too_soon),
            "{answers:?}"
        );
        assert!(
            answers[16..].contains(&too_soon),
            "writes past the burst are refused: {answers:?}"
        );
        // hiding again changes nothing, writes nothing, and is not refused
        assert_eq!(act(&h, "l0:hide").await, Ok(()));
    }
}
