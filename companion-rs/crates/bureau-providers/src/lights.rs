//! The lights, whatever their kind (lights.py `Lights` and `LightKind`): what the board is told
//! about them (`payload`) and its taps (`handle`). What a kind of light can do, and how it is
//! reached, is its adapter's business (`LightKind`).
//!
//! Kinds: `govee` (LAN, `govee.rs`), `govee-ble` (Bluetooth, `govee_ble.rs`; on Windows only so
//! far, elsewhere it is listed as unreachable and answers "not supported") and `apple` (refused
//! at start-up, as Python does on any OS but macOS, M3). Lights the companion can't find are
//! never shown as off.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use bureau_core::actions::ActionError;
use bureau_core::light_layout::{self, Entry, Layout, MAX_ALL};
use bureau_core::lights::{
    KELVIN_MAX, KELVIN_MIN, LightConfig, MAX_LIGHTS, Request, Tap, parse_request,
};
use bureau_core::telemetry::LightRecord;
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;
use serde_json::{Map, Value};

use crate::govee::{GoveeLan, Hue, Ports};
use crate::govee_cloud::SceneCloud;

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

    /// What the board is told about this light, on top of its id, name and unknown `on`.
    fn describe(&self, c: &LightConfig, now: Instant) -> Map<String, Value>;

    /// Ok, or why no tap can reach this light right now.
    fn ready(&self, _c: &LightConfig) -> Result<(), ActionError> {
        Ok(())
    }

    /// Do it. Blocking work belongs here: the lights' action handler calls it on a worker thread.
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

    /// The settings' rules first (`bureau_core::lights::check`), then whether this build refuses
    /// the kind.
    fn claim(&self, c: &mut LightConfig) -> Option<String> {
        bureau_core::lights::check(c).or_else(|| self.refused.map(str::to_owned))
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

/// Per channel, as the board's `TAP_RGB_TOL`: Govee may round a colour it was asked for.
pub const COLOR_TOL: u8 = 8;
/// In kelvin, as the board's `TAP_CT_TOL`.
pub const KELVIN_TOL: u16 = 100;

/// What one member of a group reports (its `describe`, read back).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reading {
    /// Some: it reports a state.
    pub on: Option<bool>,
    /// With `on` None: `searching` or `unreachable`. None with `on` None: it can't report one.
    pub link: Option<Link>,
    pub brightness: Option<u8>,
    pub can_color: bool,
    pub color: Option<(u8, u8, u8)>,
    pub kelvin: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Searching,
    Unreachable,
}

impl Reading {
    /// Reads what a `LightKind::describe` put in an entry.
    pub fn from_item(item: &Map<String, Value>) -> Self {
        let color = item
            .get("color")
            .and_then(Value::as_str)
            .and_then(|c| c.strip_prefix('#'))
            .filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|h| {
                let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
                Some((byte(0)?, byte(2)?, byte(4)?))
            });
        Self {
            on: item.get("on").and_then(Value::as_bool),
            link: match item.get("link") {
                None | Some(Value::Null) => None,
                Some(v) if v.as_str() == Some("searching") => Some(Link::Searching),
                // "unreachable", or a value no kind sends today: read as unreachable, never as
                // found (unknown is never shown as fine).
                Some(_) => Some(Link::Unreachable),
            },
            brightness: item
                .get("brightness")
                .and_then(Value::as_u64)
                .map(|b| b.clamp(1, 100) as u8),
            can_color: item.get("can_color").and_then(Value::as_bool) == Some(true),
            color,
            kelvin: item
                .get("kelvin")
                .and_then(Value::as_u64)
                .map(|k| k.clamp(u64::from(KELVIN_MIN), u64::from(KELVIN_MAX)) as u16),
        }
    }

    /// A member that answers with a state.
    fn reachable(&self) -> bool {
        self.on.is_some()
    }
}

/// What a group of lights is, from what its members report (spec section 2, PROTOCOL.md
/// `lights`, Groups).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupState {
    /// None: unknown (`link` says why, or nothing does when a member can't report a state).
    pub on: Option<bool>,
    pub link: Option<Link>,
    pub brightness: Option<u8>,
    /// Always true: the companion switches each member its own way.
    pub can_on_off: bool,
    pub can_color: bool,
    pub color: Option<(u8, u8, u8)>,
    pub kelvin: Option<u16>,
    pub count: u8,
    /// Members on.
    pub members_on: u8,
    /// Members that don't answer.
    pub missing: u8,
}

impl GroupState {
    /// The `group` object and the group's ordinary fields, as a `lights` entry carries them
    /// (beside `id`, `name` and `kind`). Never `scenes` or `via`.
    pub fn write_into(&self, item: &mut Map<String, Value>) {
        item.insert("on".into(), self.on.map_or(Value::Null, Value::Bool));
        if let Some(link) = self.link {
            item.insert(
                "link".into(),
                match link {
                    Link::Searching => "searching",
                    Link::Unreachable => "unreachable",
                }
                .into(),
            );
        }
        if let Some(b) = self.brightness {
            item.insert("brightness".into(), b.into());
        }
        item.insert("can_on_off".into(), self.can_on_off.into());
        if self.can_color {
            item.insert("can_color".into(), true.into());
        }
        if let Some((r, g, b)) = self.color {
            item.insert("color".into(), format!("#{r:02X}{g:02X}{b:02X}").into());
        } else if let Some(k) = self.kelvin {
            item.insert("kelvin".into(), k.into());
        }
        item.insert(
            "group".into(),
            serde_json::json!({"count": self.count, "on": self.members_on, "missing": self.missing}),
        );
    }
}

fn close(a: u8, b: u8) -> bool {
    a.abs_diff(b) <= COLOR_TOL
}

/// Derives a group from its members (1 to 8 of them), row by row as PROTOCOL.md lists them.
pub fn group_state(members: &[Reading]) -> GroupState {
    let count = members.len().min(usize::from(u8::MAX)) as u8;
    let reachable: Vec<&Reading> = members.iter().filter(|m| m.reachable()).collect();
    let missing = members
        .iter()
        .filter(|m| !m.reachable() && m.link.is_some())
        .count() as u8;
    let lit: Vec<&Reading> = reachable
        .iter()
        .copied()
        .filter(|m| m.on == Some(true))
        .collect();
    let members_on = lit.len() as u8;
    // `on`, and `link` when no member answers.
    let (on, link) = if members.iter().any(|m| !m.reachable() && m.link.is_none()) {
        (None, None) // a member can't report a state: nothing can be said
    } else if reachable.is_empty() {
        let all_searching =
            !members.is_empty() && members.iter().all(|m| m.link == Some(Link::Searching));
        (
            None,
            Some(if all_searching {
                Link::Searching
            } else {
                Link::Unreachable
            }),
        )
    } else {
        // every reachable member on: true; all off: false; mixed: true (group.on tells)
        (Some(!lit.is_empty()), None)
    };
    let lit_brightness: Vec<u32> = lit
        .iter()
        .filter_map(|m| m.brightness.map(u32::from))
        .collect();
    let brightness = (!lit_brightness.is_empty()).then(|| {
        let sum: u32 = lit_brightness.iter().sum();
        let n = lit_brightness.len() as u32;
        ((sum + n / 2) / n).clamp(1, 100) as u8
    });
    // colour / white: only when every lit member shows the same one
    let color = lit.first().and_then(|first| first.color).filter(|c| {
        lit.iter().all(|m| {
            m.color
                .is_some_and(|x| close(x.0, c.0) && close(x.1, c.1) && close(x.2, c.2))
        })
    });
    let kelvin = lit.first().and_then(|first| first.kelvin).filter(|k| {
        lit.iter()
            .all(|m| m.kelvin.is_some_and(|x| x.abs_diff(*k) <= KELVIN_TOL))
    });
    GroupState {
        on,
        link,
        brightness,
        can_on_off: true,
        can_color: !members.is_empty() && members.iter().all(|m| m.can_color),
        color,
        kelvin,
        count,
        members_on,
        missing,
    }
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

/// The board cuts a name to 31 bytes; `all` sends no more.
const ALL_NAME_BYTES: usize = 31;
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

    /// What one member reports; a scene button reports nothing.
    fn describe(&self, c: &LightConfig, now: Instant) -> Map<String, Value> {
        if c.is_scene() {
            return Map::new();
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
            item.insert("on".into(), Value::Null);
            item.insert("can_on_off".into(), true.into());
            item.extend(self.describe(c, now));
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

    fn group_item(&self, e: &Entry, now: Instant) -> Map<String, Value> {
        let readings: Vec<Reading> = self
            .members(e)
            .iter()
            .map(|c| Reading::from_item(&self.describe(c, now)))
            .collect();
        let mut item = Map::new();
        item.insert("id".into(), e.id.clone().into());
        item.insert("name".into(), e.name.clone().into());
        item.insert("kind".into(), "light".into());
        group_state(&readings).write_into(&mut item);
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
    /// searching, unreachable, or a scene button. From the same readings the board is sent
    /// (`Reading`, the one reader of a kind's `link`), never read back from the message.
    pub fn statuses(&self) -> Vec<LightRecord> {
        self.statuses_at(Instant::now())
    }

    pub fn statuses_at(&self, now: Instant) -> Vec<LightRecord> {
        let state = |link: Option<Link>| match link {
            None => "found",
            Some(Link::Searching) => "searching",
            Some(Link::Unreachable) => "unreachable",
        };
        let layout = self.layout();
        layout
            .shown()
            .iter()
            .filter_map(|e| {
                // The names the board is sent: a group's own, a light's from its settings.
                let (name, state) = if e.group.is_some() {
                    let readings: Vec<Reading> = self
                        .members(e)
                        .iter()
                        .map(|c| Reading::from_item(&self.describe(c, now)))
                        .collect();
                    (&e.name, state(group_state(&readings).link))
                } else {
                    let c = self.light(&e.id)?;
                    if c.is_scene() {
                        (&c.name, "scene")
                    } else {
                        let link = Reading::from_item(&self.describe(c, now)).link;
                        (&c.name, state(link))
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
                        "name": bureau_core::text::clip_utf8(&e.name, ALL_NAME_BYTES),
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
        kind.tap(light, &req)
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
                .filter_map(|(_, c)| Reading::from_item(&self.describe(c, now)).on)
                .collect();
            let all_on = !states.is_empty() && states.iter().all(|on| *on);
            req.tap = Some(if all_on { Tap::Off } else { Tap::On });
        }
        let results: Vec<Result<(), ActionError>> = std::thread::scope(|scope| {
            let req = &req;
            let workers: Vec<_> = reachable
                .iter()
                .map(|(kind, c)| scope.spawn(move || kind.tap(c, req)))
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
            Err(light_layout::WriteError::Refused(why)) if why == "unknown id" => {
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

    #[test]
    fn a_link_value_no_kind_sends_reads_as_unreachable_never_found() {
        let read = |v: Value| Reading::from_item(v.as_object().unwrap()).link;
        assert_eq!(read(json!({"link": "glowing"})), Some(Link::Unreachable));
        assert_eq!(read(json!({"link": 3})), Some(Link::Unreachable));
        assert_eq!(read(json!({"link": "searching"})), Some(Link::Searching));
        assert_eq!(read(json!({"on": true})), None);
    }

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
    fn the_status_page_is_told_each_lights_state_from_its_reading() {
        struct Lit;
        impl LightKind for Lit {
            fn kind(&self) -> &'static str {
                "lit"
            }
            fn describe(&self, _c: &LightConfig, _now: Instant) -> Map<String, Value> {
                let mut m = Map::new();
                m.insert("on".into(), true.into());
                m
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
        let read = feed.read().unwrap().unwrap();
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

    fn lit(bri: u8) -> Reading {
        Reading {
            on: Some(true),
            brightness: Some(bri),
            can_color: true,
            ..Reading::default()
        }
    }
    fn dark() -> Reading {
        Reading {
            on: Some(false),
            brightness: Some(50),
            can_color: true,
            ..Reading::default()
        }
    }
    fn away() -> Reading {
        Reading {
            link: Some(Link::Unreachable),
            can_color: true,
            ..Reading::default()
        }
    }
    fn searching() -> Reading {
        Reading {
            link: Some(Link::Searching),
            can_color: true,
            ..Reading::default()
        }
    }
    fn red(r: u8, mut m: Reading) -> Reading {
        m.color = Some((r, 0, 0));
        m
    }
    fn white(k: u16, mut m: Reading) -> Reading {
        m.kelvin = Some(k);
        m
    }

    // ---- group_state: one test per derivation row ----------------------------------------

    #[test]
    fn row_every_reachable_member_on() {
        let g = group_state(&[lit(40), lit(60)]);
        assert_eq!((g.on, g.link), (Some(true), None));
        assert_eq!((g.count, g.members_on, g.missing), (2, 2, 0));
    }

    #[test]
    fn row_every_reachable_member_off() {
        let g = group_state(&[dark(), dark()]);
        assert_eq!((g.on, g.link), (Some(false), None));
        assert_eq!((g.count, g.members_on, g.missing), (2, 0, 0));
    }

    #[test]
    fn row_mixed_is_on_with_fewer_members_on_than_reachable() {
        let g = group_state(&[lit(40), dark()]);
        assert_eq!(g.on, Some(true));
        assert_eq!((g.count, g.members_on, g.missing), (2, 1, 0));
        assert!(g.members_on < g.count - g.missing);
    }

    #[test]
    fn row_a_member_not_answering_is_counted_and_left_out_of_on() {
        let g = group_state(&[lit(40), away()]);
        assert_eq!((g.on, g.link), (Some(true), None));
        assert_eq!((g.count, g.members_on, g.missing), (2, 1, 1));
        assert_eq!(
            g.members_on,
            g.count - g.missing,
            "settled for an on request"
        );
        let g = group_state(&[dark(), away(), searching()]);
        assert_eq!((g.on, g.missing), (Some(false), 2));
    }

    #[test]
    fn row_no_member_answering_is_unknown_and_unreachable() {
        let g = group_state(&[away(), away()]);
        assert_eq!((g.on, g.link), (None, Some(Link::Unreachable)));
        assert_eq!((g.count, g.members_on, g.missing), (2, 0, 2));
    }

    #[test]
    fn row_searching_only_while_every_member_still_is() {
        assert_eq!(
            group_state(&[searching(), searching()]).link,
            Some(Link::Searching)
        );
        assert_eq!(
            group_state(&[searching(), away()]).link,
            Some(Link::Unreachable)
        );
    }

    #[test]
    fn row_a_member_that_cannot_report_leaves_on_unknown_without_a_link() {
        let apple = Reading::default();
        for members in [[lit(40), apple], [away(), apple], [apple, apple]] {
            let g = group_state(&members);
            assert_eq!((g.on, g.link), (None, None), "{members:?}");
        }
        assert_eq!(group_state(&[lit(40), Reading::default()]).members_on, 1);
    }

    #[test]
    fn row_brightness_is_the_average_of_the_lit_members_that_report_one() {
        assert_eq!(
            group_state(&[lit(40), lit(61)]).brightness,
            Some(51),
            "rounded"
        );
        // an off member, one that doesn't answer, and a lit one without a value are left out
        let no_bri = Reading {
            on: Some(true),
            ..Reading::default()
        };
        assert_eq!(
            group_state(&[lit(30), dark(), away(), no_bri]).brightness,
            Some(30)
        );
        assert_eq!(group_state(&[dark(), dark()]).brightness, None);
        assert_eq!(group_state(&[no_bri, no_bri]).brightness, None);
    }

    #[test]
    fn row_a_group_can_always_switch() {
        assert!(group_state(&[away(), away()]).can_on_off);
        assert!(group_state(&[Reading::default()]).can_on_off);
    }

    #[test]
    fn row_a_group_takes_colours_only_when_every_member_does() {
        assert!(group_state(&[lit(1), dark(), away()]).can_color);
        let plain = Reading {
            can_color: false,
            ..lit(1)
        };
        assert!(!group_state(&[lit(1), plain]).can_color);
    }

    #[test]
    fn row_colour_only_when_every_lit_member_agrees_within_the_tolerance() {
        let g = group_state(&[red(200, lit(1)), red(200 - COLOR_TOL, lit(1))]);
        assert_eq!(g.color, Some((200, 0, 0)));
        assert_eq!(g.kelvin, None);
        let g = group_state(&[red(200, lit(1)), red(200 - COLOR_TOL - 1, lit(1))]);
        assert_eq!(g.color, None, "one step past the tolerance");
        // members that are off or not answering don't vote
        let g = group_state(&[red(200, lit(1)), red(10, dark()), away()]);
        assert_eq!(g.color, Some((200, 0, 0)));
        // a lit member with no colour known: unknown, never black
        assert_eq!(group_state(&[red(200, lit(1)), lit(1)]).color, None);
        // nobody lit: nothing to agree on
        assert_eq!(group_state(&[red(200, dark()), dark()]).color, None);
    }

    #[test]
    fn row_white_only_when_every_lit_member_agrees_within_the_tolerance() {
        let g = group_state(&[white(2700, lit(1)), white(2700 + KELVIN_TOL, lit(1))]);
        assert_eq!(g.kelvin, Some(2700));
        assert_eq!(g.color, None);
        let g = group_state(&[white(2700, lit(1)), white(2700 + KELVIN_TOL + 1, lit(1))]);
        assert_eq!(g.kelvin, None);
        // a colour and a white together agree on neither
        let g = group_state(&[white(2700, lit(1)), red(200, lit(1))]);
        assert_eq!((g.color, g.kelvin), (None, None));
    }

    #[test]
    fn row_a_group_never_carries_scenes_or_via() {
        let mut item = Map::new();
        group_state(&[red(200, lit(70)), lit(70)]).write_into(&mut item);
        assert!(!item.contains_key("scenes") && !item.contains_key("via"));
        let mut item = Map::new();
        group_state(&[red(200, lit(70)), red(200, lit(50))]).write_into(&mut item);
        assert_eq!(
            Value::Object(item),
            json!({"on": true, "brightness": 60, "can_on_off": true, "can_color": true,
                   "color": "#C80000", "group": {"count": 2, "on": 2, "missing": 0}})
        );
    }

    #[test]
    fn a_reading_comes_back_from_describe() {
        let item = json!({"on": true, "brightness": 80, "can_color": true, "color": "#FF7A00"});
        let r = Reading::from_item(item.as_object().unwrap());
        assert_eq!(
            (r.on, r.brightness, r.can_color, r.color),
            (Some(true), Some(80), true, Some((255, 122, 0)))
        );
        let item = json!({"link": "searching", "kelvin": 99999});
        let r = Reading::from_item(item.as_object().unwrap());
        assert_eq!(
            (r.on, r.link, r.kelvin),
            (None, Some(Link::Searching), Some(9000))
        );
        assert_eq!(Reading::from_item(&Map::new()), Reading::default());
    }

    // ---- Lights: layout, fan-out, hide and show -------------------------------------------

    /// Reports what it is told per light, reaches nothing, and records what it is asked.
    #[derive(Default)]
    struct Fake {
        state: Mutex<HashMap<String, Map<String, Value>>>,
        lost: HashSet<String>,
        fail: HashSet<String>,
        taps: Mutex<Vec<String>>,
        active: AtomicUsize,
        peak: AtomicUsize,
    }
    impl Fake {
        fn say(&self, id: &str, item: Value) {
            self.state
                .lock()
                .unwrap()
                .insert(id.into(), item.as_object().unwrap().clone());
        }
    }
    impl LightKind for Fake {
        fn kind(&self) -> &'static str {
            "govee"
        }
        fn describe(&self, c: &LightConfig, _now: Instant) -> Map<String, Value> {
            self.state
                .lock()
                .unwrap()
                .get(&c.id)
                .cloned()
                .unwrap_or_else(|| json!({"link": "unreachable"}).as_object().unwrap().clone())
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
        let (configs, _) = bureau_core::lights::lights(&cfg.rest);
        let layout = light_layout::of_rest(&cfg.rest).unwrap();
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
        w.fake.say("l0", json!({"on": true, "brightness": 40}));
        w.fake.say("l1", json!({"on": false, "brightness": 90}));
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
        w.fake.say("l0", json!({"on": true}));
        w.fake.say("l1", json!({"on": true}));
        assert_eq!(toggled(&w), ["l0 Some(Off)", "l1 Some(Off)"]);
        w.fake.say("l1", json!({"on": false}));
        assert_eq!(
            toggled(&w),
            ["l0 Some(On)", "l1 Some(On)"],
            "mixed turns all on"
        );
        w.fake.say("l0", json!({"on": false}));
        assert_eq!(toggled(&w), ["l0 Some(On)", "l1 Some(On)"]);
    }

    #[test]
    fn a_ready_but_silent_member_does_not_keep_a_lit_group_from_toggling_off() {
        let w = world(2, PAIR, Fake::default());
        w.fake.say("l0", json!({"on": true}));
        w.fake.say("l1", json!({})); // ready, but can't say whether it is on
        w.lights.handle("pair:toggle", &|| true).unwrap();
        let mut t = w.fake.taps.lock().unwrap().clone();
        t.sort();
        assert_eq!(t, ["l0 Some(Off)", "l1 Some(Off)"]);
        // nobody says anything: nothing is known to be on, so it is on
        w.fake.taps.lock().unwrap().clear();
        w.fake.say("l0", json!({}));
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
        let (configs, _) = bureau_core::lights::lights(&cfg.rest);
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
        let (configs, _) = bureau_core::lights::lights(&cfg.rest);
        let layout = light_layout::of_rest(&cfg.rest).unwrap();
        struct Strict(Fake);
        impl LightKind for Strict {
            fn kind(&self) -> &'static str {
                "govee"
            }
            fn claim(&self, c: &mut LightConfig) -> Option<String> {
                c.ip.is_empty().then(|| MISSING_SETTINGS.to_string())
            }
            fn describe(&self, c: &LightConfig, now: Instant) -> Map<String, Value> {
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
