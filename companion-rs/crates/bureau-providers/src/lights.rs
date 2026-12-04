//! The lights, whatever their kind (lights.py `Lights` and `LightKind`): what the board is told
//! about them (`payload`) and its taps (`handle`). What a kind of light can do, and how it is
//! reached, is its adapter's business (`LightKind`).
//!
//! Kinds: `govee` (LAN, `govee.rs`), `govee-ble` and `apple`. The last two stay in the model but
//! this build can't reach them: a Bluetooth light is listed as unreachable and answers
//! "not supported" (M4); an Apple Home light is refused at start-up, as Python does on any OS
//! but macOS (M3). Lights the companion can't find are never shown as off.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bureau_core::actions::ActionError;
use bureau_core::lights::{LightConfig, MAX_LIGHTS, Request, parse_request};
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;
use serde_json::{Map, Value};

use crate::govee::{GoveeLan, Hue, Ports};

/// Orange: an agent session needs you (lights.py `ALERT_RGB`)...
pub const ALERT_RGB: (u8, u8, u8) = (255, 110, 0);
/// ...for this long, before the light goes back to its own colour.
pub const ALERT_HOLD: Duration = Duration::from_secs(5);
/// Red: the Claude plan's current session is nearly used up.
pub const USAGE_RGB: (u8, u8, u8) = (255, 0, 0);

/// What an alert has to put back on a light it borrowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Restore {
    pub on: bool,
    pub hue: Hue,
}

pub const MISSING_SETTINGS: &str = "it is missing settings (govee needs device or ip; govee-ble \
needs address; apple needs shortcut, or on + off)";

/// One kind of light, as `Lights` sees it: the interface each adapter satisfies. An adapter
/// holds the lights of its kind, what is known about them and whatever reaches them.
pub trait LightKind: Send + Sync {
    fn kind(&self) -> &'static str;

    /// Checks (and tidies) a light's settings. None: usable; else why not (logged).
    fn claim(&self, _c: &mut LightConfig) -> Option<String> {
        None
    }

    /// These are the lights of this kind, from now on.
    fn adopt(&self, _lights: &[LightConfig]) {}

    /// Start listening for, and asking for, the lights' state. Called on every session; must
    /// not block.
    fn start(&self) {}

    /// What the board is told about this light, on top of its id, name and unknown `on`.
    fn describe(&self, c: &LightConfig, now: Instant) -> Map<String, Value>;

    /// Ok, or why no tap can reach this light right now.
    fn ready(&self, _c: &LightConfig) -> Result<(), ActionError> {
        Ok(())
    }

    /// Do it. Blocking work belongs here: the dispatcher calls it on a worker thread.
    fn tap(&self, c: &LightConfig, req: &Request) -> Result<(), ActionError>;

    // Borrowing a light's colour for an alert: only for kinds that can put it back.

    /// Its state if it is known well enough to be restored (found, fresh, and a colour or a
    /// white). None: leave this light alone.
    fn colour_state(&self, _c: &LightConfig, _now: Instant) -> Option<Restore> {
        None
    }

    fn switch(&self, _c: &LightConfig, _on: bool) {}

    /// Show this colour or white.
    fn show(&self, _c: &LightConfig, _hue: Hue) {}
}

/// A kind this build can't reach: Bluetooth lights (M4) and Apple Home (M3).
pub struct Unsupported {
    kind: &'static str,
    /// Some: the kind is refused at start-up with this reason.
    refused: Option<&'static str>,
    via: Option<&'static str>,
}

impl Unsupported {
    pub fn govee_ble() -> Self {
        Self {
            kind: "govee-ble",
            refused: None,
            via: Some("bluetooth"),
        }
    }

    pub fn apple() -> Self {
        Self {
            kind: "apple",
            refused: Some(
                "Apple Home shortcuts aren't supported by this companion yet (macOS, M3)",
            ),
            via: None,
        }
    }
}

impl LightKind for Unsupported {
    fn kind(&self) -> &'static str {
        self.kind
    }

    fn claim(&self, c: &mut LightConfig) -> Option<String> {
        let settings = match self.kind {
            "govee-ble" => !c.address.is_empty(),
            _ => !c.shortcut.is_empty() || (!c.on.is_empty() && !c.off.is_empty()),
        };
        if !settings {
            return Some(MISSING_SETTINGS.into());
        }
        self.refused.map(str::to_owned)
    }

    fn describe(&self, _c: &LightConfig, _now: Instant) -> Map<String, Value> {
        let mut out = Map::new();
        if let Some(via) = self.via {
            out.insert("via".into(), via.into());
        }
        // Never found, so never shown as on or off.
        out.insert("link".into(), "unreachable".into());
        out
    }

    fn tap(&self, _c: &LightConfig, _req: &Request) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
}

pub struct Lights {
    kinds: Vec<Arc<dyn LightKind>>,
    lights: Vec<LightConfig>,
    /// The board can name any id: a flood of unknown ones must not fill the log.
    warnings: WarnBudget,
}

impl Lights {
    /// The first six usable lights of `configs`; the others are left out (logged).
    pub fn new(configs: Vec<LightConfig>, kinds: Vec<Arc<dyn LightKind>>) -> Self {
        let mut lights = Vec::new();
        for mut c in configs {
            let problem = match kinds.iter().find(|k| k.kind() == c.kind) {
                Some(k) => k.claim(&mut c),
                None => Some(MISSING_SETTINGS.to_string()),
            };
            match problem {
                Some(why) => tracing::warn!("light {}: {why}", printable(&c.id, 32)),
                None => lights.push(c),
            }
        }
        if lights.len() > MAX_LIGHTS {
            let left_out: Vec<String> = lights[MAX_LIGHTS..]
                .iter()
                .map(|c| printable(&c.id, 32))
                .collect();
            tracing::warn!(
                "the board shows {MAX_LIGHTS} lights; leaving out {} (the first ones in config.toml are kept)",
                left_out.join(", ")
            );
            lights.truncate(MAX_LIGHTS);
        }
        for k in &kinds {
            let mine: Vec<LightConfig> = lights
                .iter()
                .filter(|c| c.kind == k.kind())
                .cloned()
                .collect();
            k.adopt(&mine);
        }
        Self {
            kinds,
            lights,
            warnings: WarnBudget::default(),
        }
    }

    /// The kinds of this build, Govee on the real ports.
    pub fn system(configs: Vec<LightConfig>) -> Self {
        Self::with_ports(configs, Ports::default())
    }

    pub fn with_ports(configs: Vec<LightConfig>, ports: Ports) -> Self {
        Self::new(
            configs,
            vec![
                Arc::new(GoveeLan::new(ports)),
                Arc::new(Unsupported::govee_ble()),
                Arc::new(Unsupported::apple()),
            ],
        )
    }

    pub fn is_empty(&self) -> bool {
        self.lights.is_empty()
    }

    pub fn ids(&self) -> Vec<&str> {
        self.lights.iter().map(|c| c.id.as_str()).collect()
    }

    fn kind_of(&self, c: &LightConfig) -> Option<&Arc<dyn LightKind>> {
        self.kinds.iter().find(|k| k.kind() == c.kind)
    }

    /// Start listening for, and asking for, light status. Called on every session.
    pub fn start(&self) {
        for k in &self.kinds {
            k.start();
        }
    }

    pub fn payload(&self) -> Map<String, Value> {
        self.payload_at(Instant::now())
    }

    pub fn payload_at(&self, now: Instant) -> Map<String, Value> {
        let mut out = Vec::new();
        for c in &self.lights {
            let mut item = Map::new();
            item.insert("id".into(), c.id.clone().into());
            item.insert("name".into(), c.name.clone().into());
            if c.is_scene() {
                item.insert("kind".into(), "scene".into());
            } else {
                item.insert("kind".into(), "light".into());
                item.insert("on".into(), Value::Null);
                item.insert("can_on_off".into(), true.into());
                if let Some(k) = self.kind_of(c) {
                    item.extend(k.describe(c, now));
                }
            }
            out.push(Value::Object(item));
        }
        let mut data = Map::new();
        data.insert("lights".into(), Value::Array(out));
        data
    }

    /// `action` is `<id>:toggle`, `:on`, `:off`, `:bri:<0-100>`, `:run`, `:rgb:RRGGBB`,
    /// `:ct:<kelvin>` or `:scene:<scene id>`. Only the id is looked up (in the configured
    /// lights); nothing else the board sent is used but through the grammar.
    ///
    /// Reasons for the board: "unknown id" (no such light), "not found" (a Govee light whose
    /// address isn't known yet), "failed" (it can't do that, so nothing was sent, or sending
    /// failed), "not supported" (a kind or action this build lacks).
    pub fn handle(&self, action: &str) -> Result<(), ActionError> {
        let (id, rest) = action.split_once(':').unwrap_or((action, ""));
        let Some(light) = self.lights.iter().find(|c| c.id == id) else {
            self.warnings.warn(format_args!(
                "board asked for unknown light {}",
                printable(id, 32)
            ));
            return Err(ActionError::new("unknown id"));
        };
        let kind = self.kind_of(light).ok_or(ActionError::new("failed"))?;
        kind.ready(light)?;
        let Some(req) = parse_request(rest) else {
            self.warnings.warn(format_args!(
                "light {} can't do {}",
                printable(&light.id, 32),
                printable(rest, 32)
            ));
            return Err(ActionError::new("failed"));
        };
        kind.tap(light, &req)
    }
}

impl Lights {
    /// Turns these lights `rgb` for `hold`, then puts each back: its own colour or white
    /// temperature, and off again if it was off (brightness untouched). Blocking, `hold` and a
    /// bit. A light whose state or colour isn't known (not answering, an Apple light) is left
    /// alone: it couldn't be put back. Returns the ids that changed (lights.py `alert`).
    pub fn alert(
        &self,
        ids: &[String],
        rgb: (u8, u8, u8),
        hold: Duration,
        sleep: &dyn Fn(Duration),
    ) -> Vec<String> {
        let now = Instant::now();
        let mut go: Vec<(&Arc<dyn LightKind>, &LightConfig, Restore)> = Vec::new();
        for id in ids {
            if go.iter().any(|(_, l, _)| &l.id == id) {
                continue;
            }
            let Some(light) = self.lights.iter().find(|l| &l.id == id) else {
                continue;
            };
            if let Some(kind) = self.kind_of(light)
                && let Some(st) = kind.colour_state(light, now)
            {
                go.push((kind, light, st));
            }
        }
        let put_back = || {
            for (kind, light, st) in &go {
                kind.show(light, st.hue);
                if !st.on {
                    kind.switch(light, false);
                }
            }
        };
        for (kind, light, st) in &go {
            if !st.on {
                kind.switch(light, true);
            }
            kind.show(light, Hue::Color(rgb.0, rgb.1, rgb.2));
        }
        sleep(hold);
        put_back();
        sleep(Duration::from_secs(1));
        put_back(); // once more: Govee drops a UDP command now and then
        go.iter().map(|(_, l, _)| l.id.clone()).collect()
    }
}

/// The lights' state, sent when it changes (feeds.py `LightsFeed`); at once after a tap, through
/// the feed's `Refresher`.
pub struct LightsFeed {
    lights: Arc<Lights>,
}

impl LightsFeed {
    pub fn new(lights: Arc<Lights>) -> Self {
        Self { lights }
    }
}

impl bureau_core::feed::Feed for LightsFeed {
    fn name(&self) -> &'static str {
        "lights"
    }

    fn policy(&self) -> bureau_core::feed::Policy {
        bureau_core::feed::Policy::new(std::time::Duration::from_secs(1))
    }

    /// Only when lights are configured: without any, the board has no Lights page.
    fn capabilities(&self) -> Vec<&'static str> {
        if self.lights.is_empty() {
            vec![]
        } else {
            vec!["lights"]
        }
    }

    fn begin(&mut self, _welcome: &bureau_core::protocol::Welcome) {
        self.lights.start();
    }

    fn read(&mut self) -> Result<Option<bureau_core::feed::Payload>, String> {
        Ok(Some(self.lights.payload()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    /// A kind that reaches nothing: records what it was told, can be "not found yet".
    #[derive(Default)]
    struct Probe {
        taps: Mutex<Vec<String>>,
        lost: bool,
    }
    impl LightKind for Probe {
        fn kind(&self) -> &'static str {
            "govee"
        }
        fn claim(&self, c: &mut LightConfig) -> Option<String> {
            c.ip.is_empty().then(|| MISSING_SETTINGS.to_string())
        }
        fn describe(&self, _c: &LightConfig, _now: Instant) -> Map<String, Value> {
            let mut m = Map::new();
            m.insert("link".into(), "searching".into());
            m
        }
        fn ready(&self, _c: &LightConfig) -> Result<(), ActionError> {
            if self.lost {
                Err(ActionError::new("not found"))
            } else {
                Ok(())
            }
        }
        fn tap(&self, c: &LightConfig, req: &Request) -> Result<(), ActionError> {
            self.taps
                .lock()
                .unwrap()
                .push(format!("{} {:?}", c.id, req.tap));
            Ok(())
        }
    }

    fn cfg(id: &str, kind: &str, ip: &str) -> LightConfig {
        LightConfig {
            id: id.into(),
            name: id.to_uppercase(),
            kind: kind.into(),
            ip: ip.into(),
            ..LightConfig::default()
        }
    }

    fn lights(configs: Vec<LightConfig>, probe: Arc<Probe>) -> Lights {
        Lights::new(
            configs,
            vec![
                probe,
                Arc::new(Unsupported::govee_ble()),
                Arc::new(Unsupported::apple()),
            ],
        )
    }

    #[test]
    fn the_board_sees_unknown_state_until_the_kind_says_otherwise() {
        let l = lights(vec![cfg("desk", "govee", "10.0.0.5")], Arc::default());
        assert_eq!(
            Value::Object(l.payload()),
            json!({"lights": [{"id": "desk", "name": "DESK", "kind": "light", "on": null,
                               "can_on_off": true, "link": "searching"}]})
        );
    }

    #[test]
    fn a_light_with_missing_settings_or_an_unknown_kind_is_left_out() {
        let l = lights(
            vec![
                cfg("a", "govee", ""),
                cfg("b", "shortcuts", "x"),
                cfg("c", "govee", "10.0.0.5"),
            ],
            Arc::default(),
        );
        assert_eq!(l.ids(), ["c"]);
    }

    #[test]
    fn apple_home_is_refused_and_bluetooth_is_listed_but_not_supported() {
        let ble = LightConfig {
            address: "A4:C1".into(),
            ..cfg("strip", "govee-ble", "")
        };
        let apple = LightConfig {
            shortcut: "Movie".into(),
            ..cfg("movie", "apple", "")
        };
        let l = lights(vec![ble, apple], Arc::default());
        assert_eq!(l.ids(), ["strip"]);
        assert_eq!(l.handle("strip:on"), Err(ActionError::new("not supported")));
        assert_eq!(l.handle("movie:run"), Err(ActionError::new("unknown id")));
        let item = Value::Object(l.payload())["lights"][0].clone();
        assert!(
            item["on"].is_null(),
            "never found: never shown as on or off"
        );
        assert_eq!(
            (item["via"].clone(), item["link"].clone()),
            (json!("bluetooth"), json!("unreachable"))
        );
    }

    #[test]
    fn a_tap_says_unknown_id_then_not_found_then_failed() {
        let probe = Arc::new(Probe {
            lost: true,
            ..Probe::default()
        });
        let l = lights(vec![cfg("tv", "govee", "10.0.0.5")], probe.clone());
        let answer = |a: &str| l.handle(a).map_err(|e| e.0);
        assert_eq!(answer("nope:on"), Err("unknown id"));
        assert_eq!(answer(":on"), Err("unknown id"));
        assert_eq!(answer(""), Err("unknown id"));
        assert_eq!(answer("tv:on"), Err("not found"));
        assert_eq!(
            answer("tv:dance"),
            Err("not found"),
            "nothing can reach it: said first"
        );
        assert!(probe.taps.lock().unwrap().is_empty());
        let probe = Arc::new(Probe::default());
        let l = lights(vec![cfg("tv", "govee", "10.0.0.5")], probe.clone());
        assert_eq!(l.handle("tv:dance").map_err(|e| e.0), Err("failed"));
        assert_eq!(l.handle("tv"), Err(ActionError::new("failed")));
        assert_eq!(l.handle("tv:bri:30"), Ok(()));
        assert_eq!(*probe.taps.lock().unwrap(), ["tv Some(Bri(30))"]);
    }

    /// A kind that is told what to show, and knows each light's colour.
    #[derive(Default)]
    struct Borrowed {
        known: std::collections::HashMap<&'static str, Restore>,
        log: Mutex<Vec<String>>,
    }
    impl LightKind for Borrowed {
        fn kind(&self) -> &'static str {
            "govee"
        }
        fn describe(&self, _c: &LightConfig, _now: Instant) -> Map<String, Value> {
            Map::new()
        }
        fn tap(&self, _c: &LightConfig, _req: &Request) -> Result<(), ActionError> {
            Ok(())
        }
        fn colour_state(&self, c: &LightConfig, _now: Instant) -> Option<Restore> {
            self.known.get(c.id.as_str()).copied()
        }
        fn switch(&self, c: &LightConfig, on: bool) {
            self.log
                .lock()
                .unwrap()
                .push(format!("{} switch {on}", c.id));
        }
        fn show(&self, c: &LightConfig, hue: Hue) {
            self.log
                .lock()
                .unwrap()
                .push(format!("{} show {hue:?}", c.id));
        }
    }

    #[test]
    fn an_alert_borrows_the_colour_and_puts_it_back_twice() {
        let on = Restore {
            on: true,
            hue: Hue::Color(1, 2, 3),
        };
        let off = Restore {
            on: false,
            hue: Hue::Kelvin(2700),
        };
        let kind = Arc::new(Borrowed {
            known: [("desk", on), ("lamp", off)].into(),
            ..Borrowed::default()
        });
        let l = Lights::new(
            vec![
                cfg("desk", "govee", "10.0.0.5"),
                cfg("lamp", "govee", "10.0.0.6"),
                cfg("lost", "govee", "10.0.0.7"), // not heard from: left alone
            ],
            vec![kind.clone()],
        );
        let slept = Mutex::new(Vec::new());
        let sleep = |d: Duration| slept.lock().unwrap().push(d);
        let ids: Vec<String> = ["desk", "desk", "lamp", "lost", "nope"]
            .map(String::from)
            .into();
        let done = l.alert(&ids, ALERT_RGB, ALERT_HOLD, &sleep);
        assert_eq!(done, ["desk", "lamp"]);
        assert_eq!(
            *kind.log.lock().unwrap(),
            [
                "desk show Color(255, 110, 0)",
                "lamp switch true",
                "lamp show Color(255, 110, 0)",
                // back to their own colour, and the lamp off again, twice
                "desk show Color(1, 2, 3)",
                "lamp show Kelvin(2700)",
                "lamp switch false",
                "desk show Color(1, 2, 3)",
                "lamp show Kelvin(2700)",
                "lamp switch false",
            ]
        );
        assert_eq!(*slept.lock().unwrap(), [ALERT_HOLD, Duration::from_secs(1)]);
    }

    #[test]
    fn an_alert_leaves_lights_it_could_not_put_back_alone() {
        let l = lights(vec![cfg("desk", "govee", "10.0.0.5")], Arc::default());
        let sleep = |_: Duration| {};
        // the probe kind knows no colours; the Bluetooth kind is unsupported
        assert!(
            l.alert(&["desk".into()], ALERT_RGB, ALERT_HOLD, &sleep)
                .is_empty()
        );
    }

    #[test]
    fn the_first_six_lights_are_kept() {
        let configs = (0..8)
            .map(|n| cfg(&format!("l{n}"), "govee", "10.0.0.5"))
            .collect();
        let l = lights(configs, Arc::default());
        assert_eq!(l.ids().len(), 6);
        assert_eq!(l.handle("l6:on"), Err(ActionError::new("unknown id")));
        assert_eq!(l.handle("l5:on"), Ok(()));
    }

    #[test]
    fn the_feed_advertises_lights_only_when_there_are_some() {
        use bureau_core::feed::Feed;
        let some = LightsFeed::new(Arc::new(lights(
            vec![cfg("a", "govee", "10.0.0.5")],
            Arc::default(),
        )));
        assert_eq!(some.capabilities(), ["lights"]);
        let none = LightsFeed::new(Arc::new(lights(vec![], Arc::default())));
        assert!(none.capabilities().is_empty());
    }

    #[test]
    fn the_feed_reads_the_payload() {
        use bureau_core::feed::Feed;
        let mut feed = LightsFeed::new(Arc::new(lights(
            vec![cfg("a", "govee", "10.0.0.5")],
            Arc::default(),
        )));
        let read = feed.read().unwrap().unwrap();
        assert_eq!(read["lights"][0]["id"], "a");
        assert_eq!(feed.name(), "lights");
    }

    #[test]
    fn the_message_keeps_the_order_of_config_toml_whatever_the_kinds() {
        let ble = |id: &str| LightConfig {
            address: "A4:C1".into(),
            ..cfg(id, "govee-ble", "")
        };
        let configs = vec![
            ble("z"),
            cfg("a", "govee", "10.0.0.5"),
            ble("m"),
            cfg("b", "govee", "10.0.0.6"),
        ];
        let l = lights(configs, Arc::default());
        let ids = |l: &Lights| -> Vec<String> {
            Value::Object(l.payload())["lights"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["id"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(
            ids(&l),
            ["z", "a", "m", "b"],
            "config order, not grouped by kind or sorted"
        );
        assert_eq!(ids(&l), ids(&l), "stable from one message to the next");
        assert_eq!(l.ids(), ["z", "a", "m", "b"]);
    }
}
