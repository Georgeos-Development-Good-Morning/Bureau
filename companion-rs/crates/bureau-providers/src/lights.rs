//! The lights, whatever their kind: what the board is told
//! about them (`payload`) and its taps (`handle`). What a kind of light can do, and how it is
//! reached, is its adapter's business (`LightKind`).
//!
//! Kinds: `govee` (LAN, `govee.rs`), `govee-ble` (Bluetooth, `govee_ble.rs`; on Windows only so
//! far, elsewhere it is listed as unreachable and answers "not supported") and `apple` (refused
//! at start-up, as Python does on any OS but macOS, M3). Lights the companion can't find are
//! never shown as off.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use bureau_core::actions::ActionError;
use bureau_core::board_slots;
use bureau_core::light_layout::{self, Entry, Layout, MAX_ALL};
use bureau_core::lights::{LightConfig, MAX_LIGHTS, Request, Tap, parse_request};
use bureau_core::telemetry::LightRecord;
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;
use serde_json::{Map, Value};

use crate::govee::{GoveeLan, Ports, Status};
use crate::govee_cloud::SceneCloud;
use crate::light_reading::{Description, Link, Reading, group_state};
use crate::light_state::Borrow;

/// Orange: an agent session needs you...
pub const ALERT_RGB: (u8, u8, u8) = (255, 110, 0);
/// ...for this long, before the light goes back to its own colour.
pub const ALERT_HOLD: Duration = Duration::from_secs(5);
/// Red: the Claude plan's current session is nearly used up.
pub const USAGE_RGB: (u8, u8, u8) = (255, 0, 0);

pub use bureau_core::lights::MISSING_SETTINGS;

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

    /// What the board is told about this light, on top of its id and name.
    fn describe(&self, c: &LightConfig, now: Instant) -> Description;

    /// Ok, or why no tap can reach this light right now.
    fn ready(&self, _c: &LightConfig) -> Result<(), ActionError> {
        Ok(())
    }

    /// Do it. Blocking work belongs here: the lights' action handler calls it on a worker thread.
    fn tap(&self, c: &LightConfig, req: &Request) -> Result<(), ActionError>;

    /// Why something this kind fetches for its lights (Govee's scene lists) is failing, for the
    /// Status page.
    fn trouble(&self) -> Option<String> {
        None
    }

    // Borrowing a light for a flash: its colour is an ordinary `tap`, and so is putting it back.

    /// Its state, if it is known well enough to be put back after a flash (found, fresh; what a
    /// tap just before asked counts). None: a flash leaves this light alone.
    fn restorable(&self, _c: &LightConfig, _now: Instant) -> Option<Status> {
        None
    }

    /// Turns the light the flash's colour. A kind whose taps can hold a shared radio for long
    /// (Bluetooth) keeps this one short, so the board's own taps aren't kept waiting.
    fn flash(&self, c: &LightConfig, rgb: (u8, u8, u8)) -> Result<(), ActionError> {
        self.tap(c, &tap_request(Tap::Rgb(rgb.0, rgb.1, rgb.2)))
    }

    /// Gives the light back after a flash: these taps (`Borrow::put_back`), in order, while
    /// `ours()` (the person has not tapped the light since the put-back began). A kind with a
    /// turn per light asks `ours()` while it holds the turn, so a tap of the board's that comes
    /// meanwhile runs after the put-back and stands. `sleep` is the flash's own clock, for a
    /// kind that has to say it again.
    fn put_back(
        &self,
        c: &LightConfig,
        taps: &[Tap],
        _sleep: &dyn Fn(Duration),
        ours: &dyn Fn() -> bool,
    ) -> Result<(), ActionError> {
        for tap in taps {
            if !ours() {
                return Ok(());
            }
            self.tap(c, &tap_request(*tap))?;
        }
        Ok(())
    }
}

/// A put-back that failed is tried once more, this long after.
pub const PUT_BACK_RETRY: Duration = Duration::from_secs(1);

/// A tap as the board would have asked for it.
pub fn tap_request(tap: Tap) -> Request {
    Request {
        tap: Some(tap),
        scene: None,
        visible: None,
    }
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

    /// The settings' rules first (`bureau_core::lights::check`), then whether this build refuses
    /// the kind.
    fn claim(&self, c: &mut LightConfig) -> Option<String> {
        bureau_core::lights::check(c).or_else(|| self.refused.map(str::to_owned))
    }

    fn describe(&self, _c: &LightConfig, _now: Instant) -> Description {
        Description {
            // Never found, so never shown as on or off.
            reading: Reading::away(Link::Unreachable),
            via: self.via,
            ..Description::default()
        }
    }

    fn tap(&self, _c: &LightConfig, _req: &Request) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
}

/// Bluetooth lights: through Windows' own Bluetooth where there is one; elsewhere this build
/// can't reach them (M2 and M3 bring macOS and Linux).
fn bluetooth_kind() -> Arc<dyn LightKind> {
    #[cfg(windows)]
    {
        Arc::new(crate::govee_ble::GoveeBle::system())
    }
    #[cfg(not(windows))]
    {
        Arc::new(Unsupported::govee_ble())
    }
}

/// Whether `bluetooth_kind` reaches the lights (its `cfg(windows)`).
const BLUETOOTH: bool = cfg!(windows);

/// How this build reaches a light (the lights' report says it), or why it doesn't take it: the
/// same verdict as the claim of the kinds `with_cloud_and_layout` builds (Govee's and the
/// Bluetooth kind's are `lights::check`, Apple Home is refused), without building them.
pub fn reach(c: &mut LightConfig) -> Result<String, String> {
    let refused = match c.kind.as_str() {
        "apple" => Unsupported::apple().claim(c),
        _ => bureau_core::lights::check(c),
    };
    if let Some(why) = refused {
        return Err(why);
    }
    Ok(match c.kind.as_str() {
        "govee" if !c.ip.is_empty() => format!("Govee at {}", printable(&c.ip, 45)),
        "govee" => "Govee, found by device id with a scan".into(),
        _ if BLUETOOTH => format!("Govee over Bluetooth at {}", c.address),
        _ => "Govee over Bluetooth: not supported on this OS yet".into(),
    })
}

/// `N of M failed` as the board shows it (N and M up to 8, the most members a group has).
fn failed_of(n: usize, m: usize) -> ActionError {
    const TABLE: [[&str; 8]; 8] = [
        [
            "1 of 1 failed",
            "1 of 2 failed",
            "1 of 3 failed",
            "1 of 4 failed",
            "1 of 5 failed",
            "1 of 6 failed",
            "1 of 7 failed",
            "1 of 8 failed",
        ],
        [
            "",
            "2 of 2 failed",
            "2 of 3 failed",
            "2 of 4 failed",
            "2 of 5 failed",
            "2 of 6 failed",
            "2 of 7 failed",
            "2 of 8 failed",
        ],
        [
            "",
            "",
            "3 of 3 failed",
            "3 of 4 failed",
            "3 of 5 failed",
            "3 of 6 failed",
            "3 of 7 failed",
            "3 of 8 failed",
        ],
        [
            "",
            "",
            "",
            "4 of 4 failed",
            "4 of 5 failed",
            "4 of 6 failed",
            "4 of 7 failed",
            "4 of 8 failed",
        ],
        [
            "",
            "",
            "",
            "",
            "5 of 5 failed",
            "5 of 6 failed",
            "5 of 7 failed",
            "5 of 8 failed",
        ],
        [
            "",
            "",
            "",
            "",
            "",
            "6 of 6 failed",
            "6 of 7 failed",
            "6 of 8 failed",
        ],
        ["", "", "", "", "", "", "7 of 7 failed", "7 of 8 failed"],
        ["", "", "", "", "", "", "", "8 of 8 failed"],
    ];
    match TABLE
        .get(n.wrapping_sub(1))
        .and_then(|row| row.get(m.wrapping_sub(1)))
        .filter(|t| !t.is_empty())
    {
        Some(text) => ActionError::new(text),
        None => ActionError::new("failed"),
    }
}

pub struct Lights {
    kinds: Vec<Arc<dyn LightKind>>,
    /// Every usable light, in `[[lights]]` order, grouped or not.
    lights: Vec<LightConfig>,
    /// Which entries the board shows, in what order (the file's `[[light_groups]]` and
    /// `[light_board]`); changed by `set_hidden`.
    layout: RwLock<Layout>,
    /// `config.toml`, where `hide` and `show` are recorded. None: they are refused, and the
    /// board is not sent `all` (it would offer an Edit button that can't work).
    config_path: Option<PathBuf>,
    /// One `set_hidden` at a time, so its checks and its write see the same layout. The layout
    /// lock itself is only taken to read or to swap, never across the file write. (Not a
    /// throttle: how many writes the board may cause is the lights integration's allowance.)
    edit_gate: Mutex<()>,
    /// The lights a flash has borrowed: what each was, and what the person asked of it since.
    borrowed: Mutex<HashMap<String, Borrow>>,
    /// Lights a flash couldn't put back: what each is to be put back to by the next flash (whose
    /// own reading of the light would be the alert's colour), until the board taps it.
    unreturned: Mutex<HashMap<String, Borrow>>,
    /// The board can name any id: a flood of unknown ones must not fill the log.
    warnings: WarnBudget,
}

impl Lights {
    /// The usable lights of `configs`, each its own entry in file order, none hidden: no groups
    /// and no `hide`/`show`.
    pub fn new(configs: Vec<LightConfig>, kinds: Vec<Arc<dyn LightKind>>) -> Self {
        Self::with_layout(configs, kinds, None, None)
    }

    /// As `new`, with `layout` (from the config's `[[light_groups]]` and `[light_board]`) and the
    /// file `hide` and `show` write to.
    pub fn with_layout(
        configs: Vec<LightConfig>,
        kinds: Vec<Arc<dyn LightKind>>,
        layout: Option<Layout>,
        config_path: Option<PathBuf>,
    ) -> Self {
        let mut lights = Vec::new();
        for mut c in configs {
            let problem = match kinds.iter().find(|k| k.kind() == c.kind) {
                Some(k) => k.claim(&mut c),
                // a kind no adapter takes: `check` says why (an unknown kind)
                None => Some(
                    bureau_core::lights::check(&mut c).unwrap_or_else(|| MISSING_SETTINGS.into()),
                ),
            };
            match problem {
                Some(why) => tracing::warn!("light {}: {why}", printable(&c.id, 32)),
                None => lights.push(c),
            }
        }
        // A light this build can't use is in no entry; the layout keeps the rest.
        let layout = match layout {
            Some(mut l) => {
                l.retain_lights(&|id| lights.iter().any(|c| c.id == id));
                l
            }
            None => light_layout::parse(&toml::Table::new(), &lights).unwrap_or_default(),
        };
        if let Some(w) = &layout.warning {
            tracing::warn!("{w}");
        }
        let left_out: Vec<String> = layout
            .entries()
            .iter()
            .filter(|e| !e.hidden)
            .skip(MAX_LIGHTS)
            .map(|e| printable(&e.id, 32))
            .collect();
        if !left_out.is_empty() {
            tracing::warn!(
                "the board shows {MAX_LIGHTS} lights; leaving out {} (hide one to show them; the first ones are kept)",
                left_out.join(", ")
            );
        }
        if layout.entries().len() > MAX_ALL {
            tracing::warn!(
                "{} entries; the board's Edit list holds {MAX_ALL} (the ones on the board are always in it)",
                layout.entries().len()
            );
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
            layout: RwLock::new(layout),
            config_path,
            edit_gate: Mutex::new(()),
            borrowed: Mutex::default(),
            unreturned: Mutex::default(),
            warnings: WarnBudget::default(),
        }
    }

    /// The kinds of this build, Govee on the real ports.
    pub fn system(configs: Vec<LightConfig>) -> Self {
        Self::with_ports(configs, Ports::default())
    }

    /// `cloud` is Govee's cloud for scenes: None without an API key.
    pub fn system_with_layout(
        configs: Vec<LightConfig>,
        layout: Option<Layout>,
        config_path: PathBuf,
        cloud: Option<Arc<dyn SceneCloud>>,
    ) -> Self {
        Self::with_cloud_and_layout(configs, Ports::default(), cloud, layout, Some(config_path))
    }

    pub fn with_ports(configs: Vec<LightConfig>, ports: Ports) -> Self {
        Self::with_ports_and_layout(configs, ports, None, None)
    }

    pub fn with_ports_and_layout(
        configs: Vec<LightConfig>,
        ports: Ports,
        layout: Option<Layout>,
        config_path: Option<PathBuf>,
    ) -> Self {
        Self::with_cloud_and_layout(configs, ports, None, layout, config_path)
    }

    pub fn with_cloud(
        configs: Vec<LightConfig>,
        ports: Ports,
        cloud: Option<Arc<dyn SceneCloud>>,
    ) -> Self {
        Self::with_cloud_and_layout(configs, ports, cloud, None, None)
    }

    pub fn with_cloud_and_layout(
        configs: Vec<LightConfig>,
        ports: Ports,
        cloud: Option<Arc<dyn SceneCloud>>,
        layout: Option<Layout>,
        config_path: Option<PathBuf>,
    ) -> Self {
        Self::with_layout(
            configs,
            vec![
                Arc::new(GoveeLan::with_cloud(ports, cloud)),
                bluetooth_kind(),
                Arc::new(Unsupported::apple()),
            ],
            layout,
            config_path,
        )
    }

    pub fn is_empty(&self) -> bool {
        self.lights.is_empty()
    }

    fn layout(&self) -> std::sync::RwLockReadGuard<'_, Layout> {
        self.layout.read().unwrap_or_else(|e| e.into_inner())
    }

    /// The ids the board may name: every entry (shown or hidden, light or group), in order.
    pub fn ids(&self) -> Vec<String> {
        self.layout()
            .entries()
            .iter()
            .map(|e| e.id.clone())
            .collect()
    }

    /// Whether `id` is an entry the board may name.
    pub fn knows(&self, id: &str) -> bool {
        self.layout().entry(id).is_some()
    }

    fn kind_of(&self, c: &LightConfig) -> Option<&Arc<dyn LightKind>> {
        self.kinds.iter().find(|k| k.kind() == c.kind)
    }

    fn light(&self, id: &str) -> Option<&LightConfig> {
        self.lights.iter().find(|c| c.id == id)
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

    /// What one light says of itself; a scene button has no state to report.
    fn describe(&self, c: &LightConfig, now: Instant) -> Description {
        if c.is_scene() {
            return Description::default();
        }
        self.kind_of(c)
            .map(|k| k.describe(c, now))
            .unwrap_or_default()
    }

    fn light_item(&self, c: &LightConfig, now: Instant) -> Map<String, Value> {
        let mut item = Map::new();
        item.insert("id".into(), c.id.clone().into());
        item.insert("name".into(), c.name.clone().into());
        if c.is_scene() {
            item.insert("kind".into(), "scene".into());
        } else {
            item.insert("kind".into(), "light".into());
            self.describe(c, now).write_into(&mut item);
        }
        item
    }

    fn members(&self, e: &Entry) -> Vec<&LightConfig> {
        e.group
            .iter()
            .flatten()
            .filter_map(|m| self.light(m))
            .collect()
    }

    fn readings(&self, e: &Entry, now: Instant) -> Vec<Reading> {
        self.members(e)
            .iter()
            .map(|c| self.describe(c, now).reading)
            .collect()
    }

    fn group_item(&self, e: &Entry, now: Instant) -> Map<String, Value> {
        let mut item = Map::new();
        item.insert("id".into(), e.id.clone().into());
        item.insert("name".into(), e.name.clone().into());
        item.insert("kind".into(), "light".into());
        group_state(&self.readings(e, now)).write_into(&mut item);
        item
    }

    fn entry_item(&self, e: &Entry, now: Instant) -> Map<String, Value> {
        if e.group.is_some() {
            self.group_item(e, now)
        } else {
            self.light(&e.id)
                .map(|c| self.light_item(c, now))
                .unwrap_or_default()
        }
    }

    /// What each entry on the board is, for the settings window's Status page: found (it answers),
    /// searching, unreachable, or a scene button. From the same readings the board is sent, never
    /// read back from the message.
    pub fn statuses(&self) -> Vec<LightRecord> {
        self.statuses_at(Instant::now())
    }

    pub fn statuses_at(&self, now: Instant) -> Vec<LightRecord> {
        let state = |link: Option<Link>| link.map_or("found", Link::word);
        let layout = self.layout();
        layout
            .shown()
            .iter()
            .filter_map(|e| {
                // The names the board is sent: a group's own, a light's from its settings.
                let (name, state) = if e.group.is_some() {
                    let group = group_state(&self.readings(e, now));
                    (&e.name, state(group.reading.link))
                } else {
                    let c = self.light(&e.id)?;
                    if c.is_scene() {
                        (&c.name, "scene")
                    } else {
                        (&c.name, state(self.describe(c, now).reading.link))
                    }
                };
                Some(LightRecord {
                    id: printable(&e.id, 32),
                    name: printable(name, 32),
                    state,
                })
            })
            .collect()
    }

    /// `lights`: the first 6 entries not hidden, in the layout's order; and, when `hide`/`show`
    /// can be recorded, `all`: every entry up to 16, `hidden` meaning "not on the board" (also
    /// for an entry that is not hidden but past the sixth).
    pub fn payload_at(&self, now: Instant) -> Map<String, Value> {
        let layout = self.layout();
        let shown = layout.shown();
        let mut data = Map::new();
        data.insert(
            "lights".into(),
            Value::Array(
                shown
                    .iter()
                    .map(|e| Value::Object(self.entry_item(e, now)))
                    .collect(),
            ),
        );
        if self.config_path.is_some() {
            // At most 16, in order; when there are more, the ones on the board are kept and the
            // last of the others make way.
            let others_room = MAX_ALL.saturating_sub(shown.len());
            let mut others = 0;
            let all = layout
                .entries()
                .iter()
                .filter(|e| {
                    shown.iter().any(|s| s.id == e.id) || {
                        others += 1;
                        others <= others_room
                    }
                })
                .map(|e| {
                    serde_json::json!({
                        "id": e.id,
                        "name": board_slots::fit(&e.name, board_slots::LIGHT_NAME),
                        "hidden": !shown.iter().any(|s| s.id == e.id),
                        "group": e.group.is_some(),
                    })
                })
                .collect();
            data.insert("all".into(), Value::Array(all));
        }
        data
    }

    /// `action` is `<id>:toggle`, `:on`, `:off`, `:bri:<0-100>`, `:run`, `:rgb:RRGGBB`,
    /// `:ct:<kelvin>`, `:scene:<scene id>`, `:hide` or `:show`. Only the id is looked up (among
    /// the entries of the layout); nothing else the board sent is used but through the grammar.
    /// A group's id goes to every reachable member.
    ///
    /// Reasons for the board: "unknown id" (no such entry), "not found" (a Govee light whose
    /// address isn't known yet), "failed" (it can't do that, so nothing was sent, or sending
    /// failed), "not supported" (a kind or action this build lacks), "board full" (`show` with
    /// 6 entries shown), "N of M failed" (some members of a group didn't take it), "too soon" (a
    /// `hide`/`show` that would write when `may_write` says no).
    ///
    /// `may_write` is the caller's allowance of config.toml writes: asked only when a `hide` or
    /// `show` would really change the file (see `set_hidden`).
    pub fn handle(&self, action: &str, may_write: &dyn Fn() -> bool) -> Result<(), ActionError> {
        let (id, rest) = action.split_once(':').unwrap_or((action, ""));
        let entry = self.layout().entry(id).cloned();
        let Some(entry) = entry else {
            self.warnings.warn(format_args!(
                "board asked for unknown light {}",
                printable(id, 32)
            ));
            return Err(ActionError::new("unknown id"));
        };
        if let Some(Request {
            visible: Some(visible),
            ..
        }) = parse_request(rest)
        {
            return self.set_hidden(&entry.id, !visible, may_write);
        }
        if entry.group.is_some() {
            return self.handle_group(&entry, rest);
        }
        let light = self.light(id).ok_or(ActionError::new("unknown id"))?;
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
        self.tap(kind, light, &req)
    }

    /// The tap, noted if a flash has borrowed the light: what the person asks for stands.
    fn tap(
        &self,
        kind: &Arc<dyn LightKind>,
        light: &LightConfig,
        req: &Request,
    ) -> Result<(), ActionError> {
        let borrowed = || self.borrowed.lock().unwrap_or_else(|e| e.into_inner());
        let before = borrowed().get_mut(&light.id).map(|b| {
            let before = *b;
            b.tapped(req.tap);
            before
        });
        let done = kind.tap(light, req);
        if let (Err(_), Some(before)) = (&done, before)
            && let Some(b) = borrowed().get_mut(&light.id)
        {
            *b = before; // nothing came of it
        }
        if done.is_ok() {
            // what the person asked for is what it is now
            self.unreturned
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&light.id);
        }
        done
    }

    /// The same request to every member that can be reached, at once (each is a blocking call
    /// with a single light's timeout). `toggle` is `on` unless every reachable member is on.
    fn handle_group(&self, entry: &Entry, rest: &str) -> Result<(), ActionError> {
        let Some(mut req) = parse_request(rest) else {
            self.warnings.warn(format_args!(
                "group {} can't do {}",
                printable(&entry.id, 32),
                printable(rest, 32)
            ));
            return Err(ActionError::new("failed"));
        };
        // a Govee scene belongs to one light, and a scene button is not a member's state
        if req.scene.is_some() || matches!(req.tap, None | Some(Tap::Run)) {
            return Err(ActionError::new("failed"));
        }
        let now = Instant::now();
        let mut reachable: Vec<(&Arc<dyn LightKind>, &LightConfig)> = Vec::new();
        let mut why = ActionError::new("not found");
        for c in self.members(entry) {
            let Some(kind) = self.kind_of(c) else {
                continue;
            };
            match kind.ready(c) {
                Ok(()) => reachable.push((kind, c)),
                Err(e) => why = e,
            }
        }
        if reachable.is_empty() {
            return Err(why);
        }
        if req.tap == Some(Tap::Toggle) {
            // Decided by the members that report a state: one that is ready but silent (it
            // can't say) must not keep a lit group from being switched off.
            let states: Vec<bool> = reachable
                .iter()
                .filter_map(|(_, c)| self.describe(c, now).reading.on)
                .collect();
            let all_on = !states.is_empty() && states.iter().all(|on| *on);
            req.tap = Some(if all_on { Tap::Off } else { Tap::On });
        }
        let results: Vec<Result<(), ActionError>> = std::thread::scope(|scope| {
            let req = &req;
            let workers: Vec<_> = reachable
                .iter()
                .map(|(kind, c)| scope.spawn(move || self.tap(kind, c, req)))
                .collect();
            workers
                .into_iter()
                .map(|w| w.join().unwrap_or(Err(ActionError::new("failed"))))
                .collect()
        });
        let failed = results.iter().filter(|r| r.is_err()).count();
        if failed == 0 {
            Ok(())
        } else {
            Err(failed_of(failed, results.len()))
        }
    }

    /// Takes an entry off the board or puts it back, and records that in `config.toml`
    /// (`[light_board] hidden`). Ok too when nothing changes. `show` with 6 entries already on
    /// the board is "board full", before anything is written; an id that is no entry is
    /// "unknown id". The feed sends `lights` again (the lights' handler refreshes after every
    /// light action). `may_write` is asked only once the change is known to write the file (a
    /// no-op or a refusal costs nothing): false is "too soon".
    pub fn set_hidden(
        &self,
        id: &str,
        hidden: bool,
        may_write: &dyn Fn() -> bool,
    ) -> Result<(), ActionError> {
        let _one_at_a_time = self.edit_gate.lock().unwrap_or_else(|e| e.into_inner());
        {
            let layout = self.layout();
            let Some(entry) = layout.entry(id) else {
                return Err(ActionError::new("unknown id"));
            };
            if hidden {
                if entry.hidden {
                    return Ok(()); // nothing to record
                }
            } else if layout.shown().iter().any(|e| e.id == id) {
                return Ok(()); // already on the board
            } else if layout.shown_count() >= MAX_LIGHTS {
                // Also an entry that is not hidden but came after the sixth.
                return Err(ActionError::new("board full"));
            }
        }
        let Some(path) = &self.config_path else {
            return Err(ActionError::new("not supported"));
        };
        // Only writes that happen are counted: a flood of them is "too soon", not of fsyncs.
        if !may_write() {
            self.warnings
                .warn(format_args!("too many hide/show writes"));
            return Err(ActionError::new("too soon"));
        }
        match light_layout::write_hidden(path, id, hidden) {
            Ok(()) => {}
            // the file, read again, has no such entry (a hand edit since start-up)
            Err(light_layout::WriteError::UnknownId) => {
                return Err(ActionError::new("unknown id"));
            }
            Err(e) => {
                tracing::warn!("couldn't record the change to {}: {e}", printable(id, 32));
                return Err(ActionError::new("failed"));
            }
        }
        let mut layout = self.layout.write().unwrap_or_else(|e| e.into_inner());
        *layout = layout.with_hidden(id, hidden);
        Ok(())
    }
}

impl Lights {
    /// The first kind's trouble (`LightKind::trouble`), if any.
    pub fn trouble(&self) -> Option<String> {
        self.kinds.iter().find_map(|k| k.trouble())
    }

    /// Turns these lights `rgb` for `hold`, then puts each back: its own colour or white
    /// temperature, and off again if it was off (brightness untouched). Both are ordinary taps
    /// (`LightKind::flash`, `LightKind::put_back`; a light that is off is woken by its colour),
    /// to every light at once. Blocking, `hold` and a bit (over Bluetooth, a write can take
    /// seconds). A light whose state or colour isn't known (not answering, a scene, an Apple
    /// light) is left alone: it couldn't be put back. Every light the flash was sent to is put
    /// back, also one whose flash tap failed (part of it may have been written); a failed
    /// put-back is tried once more, and one still failing keeps its borrow for the next flash, so
    /// that one puts back the light's own colour, not this one. A tap made meanwhile is not
    /// undone, and one made during the put-back ends it (`Borrow`). Returns the ids that changed.
    pub fn alert(
        &self,
        ids: &[String],
        rgb: (u8, u8, u8),
        hold: Duration,
        sleep: &(dyn Fn(Duration) + Sync),
    ) -> Vec<String> {
        let now = Instant::now();
        let borrowed = || self.borrowed.lock().unwrap_or_else(|e| e.into_inner());
        let unreturned = || self.unreturned.lock().unwrap_or_else(|e| e.into_inner());
        let mut go: Vec<(&Arc<dyn LightKind>, &LightConfig)> = Vec::new();
        for id in ids {
            if go.iter().any(|(_, l)| &l.id == id) {
                continue;
            }
            let Some(light) = self.lights.iter().find(|l| &l.id == id) else {
                continue;
            };
            let Some(kind) = self.kind_of(light) else {
                continue;
            };
            let Some(now_is) = kind.restorable(light, now) else {
                continue;
            };
            // Not put back last time: it reads as the alert's colour, but is to go back to its own.
            let before = unreturned()
                .remove(&light.id)
                .or_else(|| Borrow::of(now_is));
            if let Some(b) = before {
                borrowed().insert(light.id.clone(), b);
                go.push((kind, light));
            }
        }
        if go.is_empty() {
            return Vec::new();
        }
        let lit = each(&go, |kind, light| kind.flash(light, rgb).is_ok());
        let done: Vec<String> = go
            .iter()
            .zip(&lit)
            .filter(|(_, lit)| **lit == Some(true))
            .map(|((_, l), _)| l.id.clone())
            .collect();
        if !done.is_empty() {
            sleep(hold);
        }
        // Every light the flash was sent to is put back, also one whose tap failed: part of it
        // may have been written.
        each(&go, |kind, light| {
            let Some(start) = borrowed().get(&light.id).copied() else {
                return;
            };
            let ours = || borrowed().get(&light.id) == Some(&start);
            let taps = start.put_back();
            let mut put = kind.put_back(light, &taps, sleep, &ours);
            if put.is_err() && ours() {
                sleep(PUT_BACK_RETRY);
                put = kind.put_back(light, &taps, sleep, &ours);
            }
            let left = borrowed().remove(&light.id);
            if let Err(e) = put {
                // Only ids from the user's own config.toml.
                tracing::warn!("light {} wasn't put back after a flash: {e}", light.id);
                if left == Some(start) {
                    unreturned().insert(light.id.clone(), start);
                }
            }
        });
        done
    }
}

/// `work` on every light at once (each blocking, as long as its kind takes), in order. None: that
/// worker panicked.
fn each<T: Send>(
    go: &[(&Arc<dyn LightKind>, &LightConfig)],
    work: impl Fn(&Arc<dyn LightKind>, &LightConfig) -> T + Sync,
) -> Vec<Option<T>> {
    std::thread::scope(|scope| {
        let work = &work;
        let workers: Vec<_> = go
            .iter()
            .map(|(kind, light)| scope.spawn(move || work(kind, light)))
            .collect();
        workers.into_iter().map(|w| w.join().ok()).collect()
    })
}

/// The lights' state, sent when it changes; at once after a tap, through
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

    fn label(&self) -> &'static str {
        "Lights"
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

    fn round(
        &mut self,
        _round: &bureau_core::feed::Round,
    ) -> Result<bureau_core::feed::Reading, String> {
        Ok(bureau_core::feed::Reading {
            message: Some(self.lights.payload()),
            trouble: self.lights.trouble(),
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::govee::Hue;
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
        fn describe(&self, _c: &LightConfig, _now: Instant) -> Description {
            Description {
                reading: Reading::away(Link::Searching),
                ..Description::default()
            }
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
    fn the_status_page_is_told_each_lights_state_from_its_reading() {
        struct Lit;
        impl LightKind for Lit {
            fn kind(&self) -> &'static str {
                "lit"
            }
            fn describe(&self, _c: &LightConfig, _now: Instant) -> Description {
                Description {
                    reading: Reading {
                        on: Some(true),
                        ..Reading::default()
                    },
                    ..Description::default()
                }
            }
            fn tap(&self, _c: &LightConfig, _req: &Request) -> Result<(), ActionError> {
                Ok(())
            }
        }
        let l = Lights::new(
            vec![
                cfg("desk", "lit", ""),
                cfg("lamp", "govee", "10.0.0.5"),
                LightConfig {
                    address: "A4:C1:38:12:34:56".into(),
                    ..cfg("strip", "govee-ble", "")
                },
            ],
            vec![
                Arc::new(Lit),
                Arc::new(Probe::default()),
                Arc::new(Unsupported::govee_ble()),
            ],
        );
        let got: Vec<(String, String, &str)> = l
            .statuses()
            .into_iter()
            .map(|r| (r.id, r.name, r.state))
            .collect();
        assert_eq!(
            got,
            [
                ("desk".into(), "DESK".into(), "found"),
                ("lamp".into(), "LAMP".into(), "searching"),
                ("strip".into(), "STRIP".into(), "unreachable"),
            ]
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
    fn a_malformed_bluetooth_address_is_refused_even_where_bluetooth_is_not_supported() {
        let mut c = LightConfig {
            address: "A4:C1".into(),
            ..cfg("strip", "govee-ble", "")
        };
        let why = Unsupported::govee_ble().claim(&mut c).unwrap();
        assert!(why.contains("not a Bluetooth address"), "{why}");
    }

    #[test]
    fn apple_home_is_refused_and_bluetooth_is_listed_but_not_supported() {
        let ble = LightConfig {
            address: "A4:C1:38:12:34:56".into(),
            ..cfg("strip", "govee-ble", "")
        };
        let apple = LightConfig {
            shortcut: "Movie".into(),
            ..cfg("movie", "apple", "")
        };
        let l = lights(vec![ble, apple], Arc::default());
        assert_eq!(l.ids(), ["strip"]);
        assert_eq!(
            l.handle("strip:on", &|| true),
            Err(ActionError::new("not supported"))
        );
        assert_eq!(
            l.handle("movie:run", &|| true),
            Err(ActionError::new("unknown id"))
        );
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

    /// Exactly what the board is sent, key by key: which keys there are and in what order.
    #[test]
    fn what_the_board_is_sent_about_a_light_this_build_cannot_reach_is_pinned() {
        let ble = LightConfig {
            address: "A4:C1:38:12:34:56".into(),
            ..cfg("strip", "govee-ble", "")
        };
        assert_eq!(
            serde_json::to_string(&lights(vec![ble], Arc::default()).payload()).unwrap(),
            r#"{"lights":[{"id":"strip","name":"STRIP","kind":"light","on":null,"can_on_off":true,"via":"bluetooth","link":"unreachable"}]}"#
        );
    }

    #[test]
    fn a_tap_says_unknown_id_then_not_found_then_failed() {
        let probe = Arc::new(Probe {
            lost: true,
            ..Probe::default()
        });
        let l = lights(vec![cfg("tv", "govee", "10.0.0.5")], probe.clone());
        let answer = |a: &str| l.handle(a, &|| true).map_err(|e| e.0);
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
        assert_eq!(
            l.handle("tv:dance", &|| true).map_err(|e| e.0),
            Err("failed")
        );
        assert_eq!(l.handle("tv", &|| true), Err(ActionError::new("failed")));
        assert_eq!(l.handle("tv:bri:30", &|| true), Ok(()));
        assert_eq!(*probe.taps.lock().unwrap(), ["tv Some(Bri(30))"]);
    }

    type Then = Box<dyn FnOnce() + Send>;

    /// A kind that records its taps, and knows each light's state.
    #[derive(Default)]
    struct Borrowed {
        known: std::collections::HashMap<&'static str, Status>,
        log: Mutex<Vec<String>>,
        /// Taps (as logged) that fail, each once.
        fails: Mutex<Vec<String>>,
        /// Run once, right after this tap (as logged) is made.
        during: Mutex<Option<(String, Then)>>,
        /// What every light reads as, if set (instead of `known`).
        reads: Mutex<Option<Status>>,
    }
    impl LightKind for Borrowed {
        fn kind(&self) -> &'static str {
            "govee"
        }
        fn describe(&self, _c: &LightConfig, _now: Instant) -> Description {
            Description::default()
        }
        fn tap(&self, c: &LightConfig, req: &Request) -> Result<(), ActionError> {
            let what = format!("{} {:?}", c.id, req.tap);
            self.log.lock().unwrap().push(what.clone());
            let hook = {
                let mut d = self.during.lock().unwrap();
                match d.as_ref() {
                    Some((w, _)) if *w == what => d.take(),
                    _ => None,
                }
            };
            if let Some((_, then)) = hook {
                then();
            }
            let mut fails = self.fails.lock().unwrap();
            match fails.iter().position(|f| *f == what) {
                Some(i) => {
                    fails.remove(i);
                    Err(ActionError::new("failed"))
                }
                None => Ok(()),
            }
        }
        fn restorable(&self, c: &LightConfig, _now: Instant) -> Option<Status> {
            let reads = *self.reads.lock().unwrap();
            reads.or_else(|| self.known.get(c.id.as_str()).copied())
        }
    }

    /// A board tap made while the flash puts the light back wins: the put-back's next steps
    /// are dropped.
    #[test]
    fn a_tap_made_during_the_put_back_stops_it() {
        let kind = Arc::new(Borrowed {
            known: [("lamp", status(false, Some(Hue::Kelvin(2700))))].into(),
            ..Borrowed::default()
        });
        let l = Arc::new(Lights::new(
            vec![cfg("lamp", "govee", "10.0.0.6")],
            vec![kind.clone()],
        ));
        let board = Arc::downgrade(&l);
        *kind.during.lock().unwrap() = Some((
            "lamp Some(Kelvin(2700))".into(),
            Box::new(move || {
                let l = board.upgrade().unwrap();
                assert_eq!(l.handle("lamp:rgb:00FF00", &|| true), Ok(()));
            }),
        ));
        l.alert(&["lamp".into()], ALERT_RGB, ALERT_HOLD, &|_| {});
        assert_eq!(
            *kind.log.lock().unwrap(),
            [
                "lamp Some(Rgb(255, 110, 0))",
                "lamp Some(Kelvin(2700))",
                "lamp Some(Rgb(0, 255, 0))"
            ],
            "the board's green stands: no Off after it"
        );
    }

    /// A flash tap that fails may have been written: the light is put back anyway, a failed
    /// put-back is tried once more, and one that fails twice is remembered, so the next flash
    /// puts back the light's own colour, not the alert's.
    #[test]
    fn a_failed_flash_or_put_back_still_puts_the_light_back() {
        let kind = Arc::new(Borrowed {
            known: [("desk", status(true, Some(Hue::Color(1, 2, 3))))].into(),
            fails: Mutex::new(vec!["desk Some(Rgb(255, 110, 0))".into()]),
            ..Borrowed::default()
        });
        let l = Lights::new(vec![cfg("desk", "govee", "10.0.0.5")], vec![kind.clone()]);
        let slept = Mutex::new(Vec::new());
        let sleep = |d: Duration| slept.lock().unwrap().push(d);
        assert!(
            l.alert(&["desk".into()], ALERT_RGB, ALERT_HOLD, &sleep)
                .is_empty()
        );
        assert_eq!(
            *kind.log.lock().unwrap(),
            ["desk Some(Rgb(255, 110, 0))", "desk Some(Rgb(1, 2, 3))"],
            "the failed flash is put back"
        );
        assert!(
            slept.lock().unwrap().is_empty(),
            "no hold for a flash that failed"
        );

        // put-back fails, then is retried and works
        kind.log.lock().unwrap().clear();
        *kind.fails.lock().unwrap() = vec!["desk Some(Rgb(1, 2, 3))".into()];
        assert_eq!(
            l.alert(&["desk".into()], ALERT_RGB, ALERT_HOLD, &sleep),
            ["desk"]
        );
        assert_eq!(
            *kind.log.lock().unwrap(),
            [
                "desk Some(Rgb(255, 110, 0))",
                "desk Some(Rgb(1, 2, 3))",
                "desk Some(Rgb(1, 2, 3))"
            ]
        );
        assert_eq!(*slept.lock().unwrap(), [ALERT_HOLD, PUT_BACK_RETRY]);

        // fails twice: the light now reads orange, but the next flash puts back its own colour
        kind.log.lock().unwrap().clear();
        *kind.fails.lock().unwrap() = vec!["desk Some(Rgb(1, 2, 3))".into(); 2];
        l.alert(&["desk".into()], ALERT_RGB, ALERT_HOLD, &sleep);
        *kind.reads.lock().unwrap() = Some(status(true, Some(Hue::Color(255, 110, 0))));
        kind.log.lock().unwrap().clear();
        l.alert(&["desk".into()], ALERT_RGB, ALERT_HOLD, &sleep);
        assert_eq!(
            *kind.log.lock().unwrap(),
            ["desk Some(Rgb(255, 110, 0))", "desk Some(Rgb(1, 2, 3))"]
        );
    }

    fn status(on: bool, hue: Option<Hue>) -> Status {
        Status {
            on,
            brightness: 50,
            hue,
        }
    }

    #[test]
    fn an_alert_borrows_the_colour_with_taps_and_puts_it_back() {
        let kind = Arc::new(Borrowed {
            known: [
                ("desk", status(true, Some(Hue::Color(1, 2, 3)))),
                ("lamp", status(false, Some(Hue::Kelvin(2700)))),
                ("tv", status(true, None)), // a scene: it couldn't be put back
            ]
            .into(),
            ..Borrowed::default()
        });
        let l = Lights::new(
            vec![
                cfg("desk", "govee", "10.0.0.5"),
                cfg("lamp", "govee", "10.0.0.6"),
                cfg("lost", "govee", "10.0.0.7"), // not heard from: left alone
                cfg("tv", "govee", "10.0.0.8"),
            ],
            vec![kind.clone()],
        );
        let slept = Mutex::new(Vec::new());
        let sleep = |d: Duration| slept.lock().unwrap().push(d);
        let ids: Vec<String> = ["desk", "desk", "lamp", "lost", "nope", "tv"]
            .map(String::from)
            .into();
        let done = l.alert(&ids, ALERT_RGB, ALERT_HOLD, &sleep);
        assert_eq!(done, ["desk", "lamp"]);
        let of = |id: &str| -> Vec<String> {
            let log = kind.log.lock().unwrap();
            log.iter()
                .filter(|t| t.starts_with(&format!("{id} ")))
                .cloned()
                .collect()
        };
        // the flash's colour is a tap (the kind wakes a light that is off), then its own back
        assert_eq!(
            of("desk"),
            ["desk Some(Rgb(255, 110, 0))", "desk Some(Rgb(1, 2, 3))"]
        );
        assert_eq!(
            of("lamp"),
            [
                "lamp Some(Rgb(255, 110, 0))",
                "lamp Some(Kelvin(2700))",
                "lamp Some(Off)"
            ]
        );
        assert_eq!(*slept.lock().unwrap(), [ALERT_HOLD]);
        assert!(l.borrowed.lock().unwrap().is_empty(), "given back");
    }

    /// The person's taps go through `Lights` while the flash holds the light (the rules
    /// themselves are `Borrow`'s, tested there).
    #[test]
    fn a_tap_made_during_an_alert_is_not_undone() {
        for (taps, put_back) in [
            (
                &["desk:off"][..],
                &["desk Some(Rgb(1, 2, 3))", "desk Some(Off)"][..],
            ),
            (&["desk:rgb:00FF00"], &[]),
            (&["desk:scene:s1"], &[]),
        ] {
            let kind = Arc::new(Borrowed {
                known: [("desk", status(true, Some(Hue::Color(1, 2, 3))))].into(),
                ..Borrowed::default()
            });
            let l = Lights::new(vec![cfg("desk", "govee", "10.0.0.5")], vec![kind.clone()]);
            let sleep = |d: Duration| {
                if d == ALERT_HOLD {
                    for tap in taps {
                        l.handle(tap, &|| true).unwrap();
                    }
                    kind.log.lock().unwrap().clear();
                }
            };
            l.alert(&["desk".into()], ALERT_RGB, ALERT_HOLD, &sleep);
            assert_eq!(*kind.log.lock().unwrap(), put_back, "{taps:?}");
            assert!(l.borrowed.lock().unwrap().is_empty(), "given back");
        }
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
    fn the_first_six_lights_are_kept_on_the_board() {
        let configs = (0..8)
            .map(|n| cfg(&format!("l{n}"), "govee", "10.0.0.5"))
            .collect();
        let l = lights(configs, Arc::default());
        assert_eq!(l.ids().len(), 8, "all are entries");
        assert_eq!(
            Value::Object(l.payload())["lights"]
                .as_array()
                .unwrap()
                .len(),
            6,
            "the board gets six"
        );
        assert!(
            l.payload().get("all").is_none(),
            "no all without a file to write"
        );
        assert_eq!(
            l.handle("l9:on", &|| true),
            Err(ActionError::new("unknown id"))
        );
        assert_eq!(l.handle("l5:on", &|| true), Ok(()));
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
        let read = feed
            .round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap()
            .unwrap();
        assert_eq!(read["lights"][0]["id"], "a");
        assert_eq!(feed.name(), "lights");
    }

    #[test]
    fn the_message_keeps_the_order_of_config_toml_whatever_the_kinds() {
        let ble = |id: &str| LightConfig {
            address: "A4:C1:38:12:34:56".into(),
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

#[cfg(test)]
mod group_tests {
    use super::*;
    use serde_json::json;
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // ---- Lights: layout, fan-out, hide and show -------------------------------------------

    /// Reports what it is told per light, reaches nothing, and records what it is asked.
    #[derive(Default)]
    struct Fake {
        state: Mutex<HashMap<String, Reading>>,
        lost: HashSet<String>,
        fail: HashSet<String>,
        taps: Mutex<Vec<String>>,
        active: AtomicUsize,
        peak: AtomicUsize,
    }
    impl Fake {
        /// `on` None: it is there, but can't say whether it is on.
        fn say(&self, id: &str, on: Option<bool>, brightness: Option<u8>) {
            let reading = Reading {
                on,
                brightness,
                ..Reading::default()
            };
            self.state.lock().unwrap().insert(id.into(), reading);
        }
    }
    impl LightKind for Fake {
        fn kind(&self) -> &'static str {
            "govee"
        }
        fn describe(&self, c: &LightConfig, _now: Instant) -> Description {
            let state = self.state.lock().unwrap();
            let reading = state.get(&c.id).copied();
            Description {
                reading: reading.unwrap_or(Reading::away(Link::Unreachable)),
                ..Description::default()
            }
        }
        fn ready(&self, c: &LightConfig) -> Result<(), ActionError> {
            if self.lost.contains(&c.id) {
                Err(ActionError::new("not found"))
            } else {
                Ok(())
            }
        }
        fn tap(&self, c: &LightConfig, req: &Request) -> Result<(), ActionError> {
            let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(60));
            self.active.fetch_sub(1, Ordering::SeqCst);
            self.taps
                .lock()
                .unwrap()
                .push(format!("{} {:?}", c.id, req.tap));
            if self.fail.contains(&c.id) {
                Err(ActionError::new("failed"))
            } else {
                Ok(())
            }
        }
    }

    struct World {
        lights: Lights,
        fake: Arc<Fake>,
        dir: tempfile::TempDir,
    }

    impl World {
        fn file(&self) -> String {
            std::fs::read_to_string(self.dir.path().join("config.toml")).unwrap()
        }
        fn ids(&self, key: &str) -> Vec<String> {
            Value::Object(self.lights.payload())[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["id"].as_str().unwrap().to_string())
                .collect()
        }
    }

    /// `n` lights `l0..` plus `extra` toml, with the file on disk for `hide` and `show`.
    fn world(n: usize, extra: &str, fake: Fake) -> World {
        let mut text = String::new();
        for i in 0..n {
            text += &format!(
                "[[lights]]\nid = \"l{i}\"\nname = \"Light {i}\"\nkind = \"govee\"\nip = \"10.0.0.{}\"\n\n",
                i + 1
            );
        }
        text += extra;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.toml"), &text).unwrap();
        let cfg = bureau_core::config::parse(&text).unwrap();
        let (configs, _) = cfg.lights();
        let layout = cfg.light_layout().unwrap();
        let fake = Arc::new(fake);
        let lights = Lights::with_layout(
            configs,
            vec![fake.clone()],
            Some(layout),
            Some(dir.path().join("config.toml")),
        );
        World { lights, fake, dir }
    }

    const PAIR: &str =
        "[[light_groups]]\nid = \"pair\"\nname = \"The pair\"\nmembers = [\"l0\", \"l1\"]\n";

    #[test]
    fn entries_go_out_in_layout_order_groups_as_one_card_and_all_follows() {
        let w = world(
            4,
            &format!("{PAIR}[light_board]\norder = [\"l3\", \"pair\"]\nhidden = [\"l2\"]\n"),
            Fake::default(),
        );
        w.fake.say("l0", Some(true), Some(40));
        w.fake.say("l1", Some(false), Some(90));
        let p = Value::Object(w.lights.payload());
        assert_eq!(
            w.ids("lights"),
            ["l3", "pair"],
            "l2 is hidden; l0 and l1 are in the group"
        );
        assert_eq!(p["lights"][1]["name"], "The pair");
        assert_eq!(p["lights"][1]["kind"], "light");
        assert_eq!(
            p["lights"][1]["group"],
            json!({"count": 2, "on": 1, "missing": 0})
        );
        assert_eq!(p["lights"][1]["on"], true);
        assert_eq!(p["lights"][1]["brightness"], 40);
        assert_eq!(
            p["all"],
            json!([
                {"id": "l3", "name": "Light 3", "hidden": false, "group": false},
                {"id": "pair", "name": "The pair", "hidden": false, "group": true},
                {"id": "l2", "name": "Light 2", "hidden": true, "group": false},
            ])
        );
    }

    #[test]
    fn all_keeps_sixteen_and_marks_what_is_past_the_sixth_as_not_on_the_board() {
        let w = world(18, "", Fake::default());
        let all = Value::Object(w.lights.payload())["all"].clone();
        assert_eq!(all.as_array().unwrap().len(), 16);
        assert_eq!(all[5]["hidden"], false);
        assert_eq!(
            all[6]["hidden"], true,
            "unhidden, but the board has no room"
        );
        assert_eq!(w.ids("lights").len(), 6);
    }

    #[test]
    fn a_group_id_fans_out_to_every_reachable_member_at_once() {
        let w = world(3, PAIR, Fake::default());
        assert_eq!(w.lights.handle("pair:bri:30", &|| true), Ok(()));
        let mut taps = w.fake.taps.lock().unwrap().clone();
        taps.sort();
        assert_eq!(taps, ["l0 Some(Bri(30))", "l1 Some(Bri(30))"]);
        assert_eq!(
            w.fake.peak.load(Ordering::SeqCst),
            2,
            "in parallel, not one after the other"
        );
        // the id of a grouped light is not an entry
        assert_eq!(
            w.lights.handle("l0:on", &|| true),
            Err(ActionError::new("unknown id"))
        );
    }

    #[test]
    fn a_member_that_cannot_be_reached_is_skipped_and_none_reachable_is_not_found() {
        let fake = Fake {
            lost: ["l1".to_string()].into(),
            ..Fake::default()
        };
        let w = world(2, PAIR, fake);
        assert_eq!(w.lights.handle("pair:off", &|| true), Ok(()));
        assert_eq!(*w.fake.taps.lock().unwrap(), ["l0 Some(Off)"]);
        let fake = Fake {
            lost: ["l0".to_string(), "l1".to_string()].into(),
            ..Fake::default()
        };
        let w = world(2, PAIR, fake);
        assert_eq!(
            w.lights.handle("pair:on", &|| true),
            Err(ActionError::new("not found"))
        );
        assert!(w.fake.taps.lock().unwrap().is_empty());
    }

    #[test]
    fn partial_failure_says_how_many() {
        let fake = Fake {
            fail: ["l1".to_string()].into(),
            ..Fake::default()
        };
        let w = world(3, PAIR, fake);
        assert_eq!(
            w.lights.handle("pair:on", &|| true),
            Err(ActionError::new("1 of 2 failed"))
        );
        assert_eq!(
            w.fake.taps.lock().unwrap().len(),
            2,
            "the others were still sent"
        );
        let fake = Fake {
            fail: ["l0".to_string(), "l1".to_string()].into(),
            ..Fake::default()
        };
        let w = world(2, PAIR, fake);
        assert_eq!(
            w.lights.handle("pair:on", &|| true),
            Err(ActionError::new("2 of 2 failed"))
        );
        assert_eq!(failed_of(3, 8).0, "3 of 8 failed");
        assert_eq!(failed_of(0, 2).0, "failed");
        assert_eq!(failed_of(9, 9).0, "failed");
    }

    #[test]
    fn toggle_on_a_group_is_on_unless_every_reachable_member_is_on() {
        let w = world(2, PAIR, Fake::default());
        let toggled = |w: &World| {
            w.fake.taps.lock().unwrap().clear();
            w.lights.handle("pair:toggle", &|| true).unwrap();
            let mut t = w.fake.taps.lock().unwrap().clone();
            t.sort();
            t
        };
        w.fake.say("l0", Some(true), None);
        w.fake.say("l1", Some(true), None);
        assert_eq!(toggled(&w), ["l0 Some(Off)", "l1 Some(Off)"]);
        w.fake.say("l1", Some(false), None);
        assert_eq!(
            toggled(&w),
            ["l0 Some(On)", "l1 Some(On)"],
            "mixed turns all on"
        );
        w.fake.say("l0", Some(false), None);
        assert_eq!(toggled(&w), ["l0 Some(On)", "l1 Some(On)"]);
    }

    #[test]
    fn a_ready_but_silent_member_does_not_keep_a_lit_group_from_toggling_off() {
        let w = world(2, PAIR, Fake::default());
        w.fake.say("l0", Some(true), None);
        w.fake.say("l1", None, None); // ready, but can't say whether it is on
        w.lights.handle("pair:toggle", &|| true).unwrap();
        let mut t = w.fake.taps.lock().unwrap().clone();
        t.sort();
        assert_eq!(t, ["l0 Some(Off)", "l1 Some(Off)"]);
        // nobody says anything: nothing is known to be on, so it is on
        w.fake.taps.lock().unwrap().clear();
        w.fake.say("l0", None, None);
        w.lights.handle("pair:toggle", &|| true).unwrap();
        assert!(
            w.fake
                .taps
                .lock()
                .unwrap()
                .iter()
                .all(|t| t.ends_with("Some(On)"))
        );
    }

    #[test]
    fn a_write_the_allowance_refuses_is_too_soon_and_only_real_writes_ask_it() {
        let w = world(7, "", Fake::default());
        // an allowance of 3 writes
        let asked = std::sync::atomic::AtomicU32::new(0);
        let allow = || asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 3;
        let answers: Vec<_> = (0..6)
            .map(|i| w.lights.set_hidden(&format!("l{i}"), true, &allow))
            .collect();
        assert_eq!(answers[..3], [Ok(()), Ok(()), Ok(())]);
        assert!(
            answers[3..]
                .iter()
                .all(|a| *a == Err(ActionError::new("too soon"))),
            "{answers:?}"
        );
        // no-ops and refusals never ask it
        let before = (w.file(), asked.load(std::sync::atomic::Ordering::SeqCst));
        for _ in 0..40 {
            let _ = w.lights.set_hidden("nope", true, &allow);
            let _ = w.lights.set_hidden("l0", true, &allow);
            let _ = w.lights.handle("l0:hide", &allow);
        }
        assert_eq!(
            (w.file(), asked.load(std::sync::atomic::Ordering::SeqCst)),
            before
        );
    }

    #[test]
    fn all_never_cuts_an_entry_on_the_board_and_names_are_cut_to_31_bytes() {
        let hidden: Vec<String> = (0..16).map(|n| format!("\"l{n}\"")).collect();
        let w = world(
            20,
            &format!("[light_board]\nhidden = [{}]\n", hidden.join(", ")),
            Fake::default(),
        );
        let p = Value::Object(w.lights.payload());
        let all = p["all"].as_array().unwrap();
        assert_eq!(all.len(), 16);
        for n in 16..20 {
            assert!(
                all.iter()
                    .any(|e| e["id"] == format!("l{n}") && e["hidden"] == false),
                "l{n} is on the board and must be in all"
            );
        }
        // the entries stay in order
        let ids: Vec<&str> = all.iter().map(|e| e["id"].as_str().unwrap()).collect();
        assert_eq!(&ids[..2], ["l0", "l1"]);
        assert_eq!(&ids[12..], ["l16", "l17", "l18", "l19"]);
        let text = "[[lights]]\nid = \"a\"\nname = \"".to_string()
            + &"é".repeat(20)
            + "\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n";
        std::fs::write(w.dir.path().join("config.toml"), &text).unwrap();
        let cfg = bureau_core::config::parse(&text).unwrap();
        let (configs, _) = cfg.lights();
        let l = Lights::with_layout(
            configs,
            vec![Arc::new(Fake::default())],
            None,
            Some(w.dir.path().join("config.toml")),
        );
        let name = Value::Object(l.payload())["all"][0]["name"].clone();
        assert_eq!(
            name.as_str().unwrap().len(),
            30,
            "cut on a character boundary"
        );
    }

    #[test]
    fn an_entry_the_file_no_longer_has_is_unknown_id_not_failed() {
        let w = world(2, "", Fake::default());
        // a hand edit takes l1 out of the file while the companion runs
        std::fs::write(
            w.dir.path().join("config.toml"),
            "[[lights]]\nid = \"l0\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n",
        )
        .unwrap();
        assert_eq!(
            w.lights.handle("l1:hide", &|| true),
            Err(ActionError::new("unknown id"))
        );
        assert_eq!(w.lights.handle("l0:hide", &|| true), Ok(()));
    }

    #[test]
    fn a_group_refuses_what_belongs_to_one_light() {
        let w = world(2, PAIR, Fake::default());
        for rest in ["scene:s1", "run", "dance", ""] {
            assert_eq!(
                w.lights.handle(&format!("pair:{rest}"), &|| true),
                Err(ActionError::new("failed")),
                "{rest:?}"
            );
        }
        assert!(w.fake.taps.lock().unwrap().is_empty());
    }

    #[test]
    fn hiding_writes_the_file_and_the_board_stops_hearing_of_the_entry() {
        let w = world(3, &format!("# mine\n{PAIR}"), Fake::default());
        assert_eq!(w.ids("lights"), ["l2", "pair"]);
        assert_eq!(w.lights.handle("l2:hide", &|| true), Ok(()));
        assert!(
            w.file().contains("# mine") && w.file().contains("hidden = [\"l2\"]"),
            "{}",
            w.file()
        );
        assert_eq!(w.ids("lights"), ["pair"]);
        assert_eq!(w.ids("all"), ["l2", "pair"]);
        assert_eq!(
            Value::Object(w.lights.payload())["all"][0]["hidden"],
            true,
            "still in all, as hidden"
        );
        assert_eq!(w.lights.handle("pair:hide", &|| true), Ok(()));
        assert_eq!(w.lights.handle("pair:show", &|| true), Ok(()));
        assert_eq!(w.lights.handle("l2:show", &|| true), Ok(()));
        assert!(w.file().contains("hidden = []"), "{}", w.file());
        assert_eq!(w.ids("lights"), ["l2", "pair"]);
    }

    #[test]
    fn a_change_that_changes_nothing_is_ok_and_writes_nothing() {
        let w = world(2, "[light_board]\nhidden = [\"l1\"]\n", Fake::default());
        let before = w.file();
        assert_eq!(w.lights.set_hidden("l1", true, &|| true), Ok(()));
        assert_eq!(w.lights.set_hidden("l0", false, &|| true), Ok(()));
        assert_eq!(w.lights.handle("l0:show", &|| true), Ok(()));
        assert_eq!(w.lights.handle("l1:hide", &|| true), Ok(()));
        assert_eq!(w.file(), before);
    }

    #[test]
    fn show_with_six_on_the_board_is_refused_before_anything_is_written() {
        let w = world(7, "[light_board]\nhidden = [\"l6\"]\n", Fake::default());
        let before = w.file();
        assert_eq!(
            w.lights.handle("l6:show", &|| true),
            Err(ActionError::new("board full"))
        );
        assert_eq!(w.file(), before);
        assert_eq!(w.lights.handle("l0:hide", &|| true), Ok(()));
        assert_eq!(w.lights.handle("l6:show", &|| true), Ok(()));
        assert_eq!(w.ids("lights"), ["l1", "l2", "l3", "l4", "l5", "l6"]);
        // an entry that is not hidden but has no room is "board full" too
        let w = world(7, "", Fake::default());
        assert_eq!(
            w.lights.handle("l6:show", &|| true),
            Err(ActionError::new("board full"))
        );
        assert_eq!(w.lights.handle("l0:hide", &|| true), Ok(()));
        assert_eq!(w.ids("lights").last().map(String::as_str), Some("l6"));
    }

    #[test]
    fn hide_and_show_only_name_entries_and_never_become_a_path_or_a_key() {
        let w = world(2, "", Fake::default());
        let before = w.file();
        for id in ["nope", "", "../../etc/passwd", "l0\nhidden", "pair"] {
            assert_eq!(
                w.lights.handle(&format!("{id}:hide"), &|| true),
                Err(ActionError::new("unknown id")),
                "{id:?}"
            );
        }
        assert_eq!(
            w.lights.set_hidden("nope", true, &|| true),
            Err(ActionError::new("unknown id"))
        );
        assert_eq!(w.file(), before);
        assert_eq!(
            w.lights.handle("l0:hide:now", &|| true),
            Err(ActionError::new("failed"))
        );
    }

    #[test]
    fn without_a_file_hide_is_not_supported_and_no_all_is_sent() {
        let fake = Arc::new(Fake::default());
        let configs = vec![LightConfig {
            id: "a".into(),
            name: "A".into(),
            kind: "govee".into(),
            ip: "10.0.0.1".into(),
            ..LightConfig::default()
        }];
        let l = Lights::with_layout(configs, vec![fake], None, None);
        assert!(l.payload().get("all").is_none());
        assert_eq!(
            l.handle("a:hide", &|| true),
            Err(ActionError::new("not supported"))
        );
    }

    #[test]
    fn a_light_the_build_cannot_use_leaves_its_group() {
        let text = "[[lights]]\nid = \"a\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n[[lights]]\nid = \"b\"\nkind = \"govee\"\n[[light_groups]]\nid = \"g\"\nmembers = [\"a\", \"b\"]\n";
        let cfg = bureau_core::config::parse(text).unwrap();
        let (configs, _) = cfg.lights();
        let layout = cfg.light_layout().unwrap();
        struct Strict(Fake);
        impl LightKind for Strict {
            fn kind(&self) -> &'static str {
                "govee"
            }
            fn claim(&self, c: &mut LightConfig) -> Option<String> {
                c.ip.is_empty().then(|| MISSING_SETTINGS.to_string())
            }
            fn describe(&self, c: &LightConfig, now: Instant) -> Description {
                self.0.describe(c, now)
            }
            fn tap(&self, c: &LightConfig, r: &Request) -> Result<(), ActionError> {
                self.0.tap(c, r)
            }
        }
        let l = Lights::with_layout(
            configs,
            vec![Arc::new(Strict(Fake::default()))],
            Some(layout),
            None,
        );
        let p = Value::Object(l.payload());
        assert_eq!(p["lights"][0]["group"]["count"], 1);
    }
}
