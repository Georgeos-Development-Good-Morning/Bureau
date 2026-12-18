//! The lights `config.toml` defines (`[[lights]]`, read as the Python companion
//! did, so its files still work) and the grammar of what the board may ask a light to do.
//! Pure: nothing here touches the network.

use crate::board_slots;
use crate::text::printable;

/// Cards on the board: PROTOCOL.md `lights`.
pub const MAX_LIGHTS: usize = 6;
/// The whites the board can ask for (Govee's LAN range).
pub const KELVIN_MIN: u16 = 2000;
pub const KELVIN_MAX: u16 = 9000;

/// One `[[lights]]` table. Which fields matter depends on `kind` (`govee`, `govee-ble`, `apple`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LightConfig {
    pub id: String,
    pub name: String,
    pub kind: String,
    /// govee: a fixed address...
    pub ip: String,
    /// ...or its device id, and the address is found on the network.
    pub device: String,
    /// apple: a scene.
    pub shortcut: String,
    /// apple: a switch made of two shortcuts.
    pub on: String,
    pub off: String,
    /// The model ("H6008"), found by the scan when not given.
    pub sku: String,
    /// govee: the scenes to offer, by name (from Govee's cloud); empty: the first ones Govee lists.
    pub scenes: Vec<String>,
    /// govee-ble: the Bluetooth address, and its model's dialect (M4).
    pub address: String,
    pub dialect: String,
}

impl LightConfig {
    /// An Apple Home scene is a button with no state.
    pub fn is_scene(&self) -> bool {
        self.kind == "apple" && !self.shortcut.is_empty()
    }
}

/// What a `[[lights]]` value reads as: a string as it is, any other scalar as text (Python's
/// `str(x)`), a table or array as nothing.
fn text(t: &toml::Table, key: &str) -> String {
    match t.get(key) {
        Some(toml::Value::String(s)) => s.clone(),
        Some(toml::Value::Integer(n)) => n.to_string(),
        Some(toml::Value::Float(f)) => f.to_string(),
        Some(toml::Value::Boolean(b)) => if *b { "True" } else { "False" }.to_string(),
        _ => String::new(),
    }
}

/// `scenes = "Sunrise"` and `scenes = ["Sunrise", "Aurora"]` both work.
fn scene_names(t: &toml::Table) -> Vec<String> {
    match t.get("scenes") {
        Some(toml::Value::String(s)) => vec![s.clone()],
        Some(toml::Value::Array(items)) => items
            .iter()
            .map(|v| match v {
                toml::Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// One `[[lights]]` table as it is written, usable or not (no `id`: an empty one).
fn entry(t: &toml::Table) -> LightConfig {
    let id = text(t, "id");
    LightConfig {
        name: if t.contains_key("name") {
            text(t, "name")
        } else {
            id.clone()
        },
        kind: text(t, "kind"),
        ip: text(t, "ip"),
        device: text(t, "device"),
        shortcut: text(t, "shortcut"),
        on: text(t, "on"),
        off: text(t, "off"),
        sku: text(t, "sku"),
        scenes: scene_names(t),
        address: text(t, "address"),
        dialect: text(t, "dialect"),
        id,
    }
}

/// The `[[lights]]` of the config, in order, and why each unusable entry was left out (the same
/// text is logged). A light whose id the board would drop (over 23 bytes, control characters)
/// is left out: it would never show. A table with no `id` is left out too (Python refused the
/// whole file there; the log says which one).
pub fn lights(rest: &toml::Table) -> (Vec<LightConfig>, Vec<String>) {
    let (mut out, mut skipped) = (Vec::new(), Vec::new());
    let Some(toml::Value::Array(items)) = rest.get("lights") else {
        return (out, skipped);
    };
    for (n, item) in items.iter().enumerate() {
        let n = n + 1;
        let Some(t) = item.as_table() else {
            skipped.push(format!("light {n}: not a table; it is left out"));
            continue;
        };
        let light = entry(t);
        if light.id.is_empty() {
            skipped.push(format!("light {n}: it has no id; it is left out"));
            continue;
        }
        if !board_slots::takes_id(&light.id) {
            // The board drops such a light (PROTOCOL.md, `lights`), so it would never show.
            skipped.push(format!(
                "light {n} ({}): its id is over {} bytes or has control characters, which the board drops; it is left out",
                printable(&format!("{:?}", text(t, "name")), 64),
                board_slots::ID
            ));
            continue;
        }
        out.push(light);
    }
    (out, skipped)
}

/// Why a light of a known kind is left out when its kind's settings are missing.
pub const MISSING_SETTINGS: &str = "it is missing settings (govee needs device or ip; govee-ble needs address; apple needs shortcut, or on + off)";

/// The kinds of light config.toml may name.
pub const KINDS: [&str; 3] = ["govee", "govee-ble", "apple"];

/// A Govee device id as the scan reports it: upper case, `:` between the pairs.
pub fn normalize_device(device: &str) -> String {
    device.trim().to_uppercase().replace('-', ":")
}

/// A Bluetooth address written `A4:C1:38:12:34:56`, `a4-c1-38-12-34-56` or `A4C138123456`: the
/// number and the address written the first way. None for anything else.
pub fn bluetooth_address(text: &str) -> Option<(u64, String)> {
    let text = text.trim();
    // Separators, if any, sit between pairs.
    let spaced = text
        .chars()
        .enumerate()
        .all(|(i, c)| (c != ':' && c != '-') || i % 3 == 2);
    let hex: String = text.chars().filter(|c| *c != ':' && *c != '-').collect();
    if !spaced || hex.len() != 12 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u64::from_str_radix(&hex, 16).ok()?;
    let upper = hex.to_ascii_uppercase();
    let pretty = upper
        .as_bytes()
        .chunks(2)
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect::<Vec<_>>()
        .join(":");
    Some((n, pretty))
}

/// Where a light can be: a private or link-local address, as commands sent to any other would
/// leave the home. (Or this computer itself: the tests' lights, and nothing leaves either.)
fn at_home(ip: std::net::Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}

/// Whether a light's settings make it usable, by the rules of its kind, and tidies them (a
/// device id and a Bluetooth address written the one way). None: usable; else why not. The one
/// place these rules live: each kind's adapter (`LightKind::claim`), `bureau doctor`, the
/// settings window and `Config::notes` all ask here. Whether this build can reach the kind at
/// all (Apple Home, Bluetooth off Windows) is the adapter's to say, on top of this.
pub fn check(c: &mut LightConfig) -> Option<String> {
    match c.kind.as_str() {
        "govee" => {
            if c.ip.is_empty() && c.device.is_empty() {
                return Some(MISSING_SETTINGS.into());
            }
            if !c.device.is_empty() {
                c.device = normalize_device(&c.device);
            }
            if c.ip.is_empty() {
                return None;
            }
            match c.ip.parse::<std::net::IpAddr>() {
                Err(_) => Some("its ip is not an address".into()),
                Ok(std::net::IpAddr::V4(ip)) if at_home(ip) => None,
                Ok(_) => Some(
                    "its ip is not on the home network (10.x, 172.16-31.x, 192.168.x or 169.254.x)"
                        .into(),
                ),
            }
        }
        "govee-ble" => {
            if c.address.is_empty() {
                return Some(MISSING_SETTINGS.into());
            }
            match bluetooth_address(&c.address) {
                Some((_, pretty)) => {
                    c.address = pretty;
                    None
                }
                None => Some("its address is not a Bluetooth address (A4:C1:38:12:34:56)".into()),
            }
        }
        "apple" => (c.shortcut.is_empty() && (c.on.is_empty() || c.off.is_empty()))
            .then(|| MISSING_SETTINGS.into()),
        other => Some(format!(
            "its kind {:?} is not govee, govee-ble or apple",
            printable(other, 24)
        )),
    }
}

/// The lights `check` keeps, tidied, and why each of the others is left out ("light <id>: ...").
pub fn usable(lights: &[LightConfig]) -> (Vec<LightConfig>, Vec<String>) {
    let (mut ok, mut why) = (Vec::new(), Vec::new());
    for l in lights {
        let mut l = l.clone();
        match check(&mut l) {
            None => ok.push(l),
            Some(problem) => why.push(format!("light {}: {problem}", printable(&l.id, 32))),
        }
    }
    (ok, why)
}

/// A Govee light as a scan heard it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard<'a> {
    /// On the network: the address it answered from and its device id.
    Lan { ip: &'a str, device: &'a str },
    /// Over Bluetooth.
    Bluetooth { address: &'a str },
}

/// How config.toml already has a light that was heard, with the id it has there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetUp {
    /// The same way.
    Same(String),
    /// On the network, but by its address alone, which the router may change.
    ByIp(String),
    /// Heard over Bluetooth; set up on the network.
    OverLan(String),
    /// Heard on the network; set up over Bluetooth.
    OverBluetooth(String),
}

/// What config.toml has, for adding a light to it (`bureau govee-scan --add`): whether a light
/// that was heard is in there already, which ids are taken and how much room the board has. It
/// reads the entries as `lights` and `check` do, so however an address is written, the light the
/// companion would reach by it is the light found here.
pub struct Known {
    /// Every entry, tidied where its settings allow. The unusable ones too: a light with a
    /// mistake in its entry is to be mended, not added a second time.
    lights: Vec<LightConfig>,
    /// The ids a new light can't have: of every light, usable or not, and of every group (they
    /// share one namespace, and a clash makes the file unreadable).
    pub taken: Vec<String>,
    /// How many of the board's `MAX_LIGHTS` cards are in use. Not the number of lights: a group
    /// is one card, and a hidden or unusable light has none.
    pub cards: usize,
}

fn tables<'a>(rest: &'a toml::Table, key: &str) -> impl Iterator<Item = &'a toml::Table> {
    rest.get(key)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
}

/// A Bluetooth address in the one spelling addresses are compared in.
fn spelled(address: &str) -> String {
    bluetooth_address(address).map_or_else(|| normalize_device(address), |(_, pretty)| pretty)
}

/// A Govee light's device id is two bytes and then its Bluetooth address. An entry whose address
/// isn't one matches nothing: the end of an id alone could be any light's.
fn same_light(device: &str, address: &str) -> bool {
    bluetooth_address(address).is_some_and(|(_, pretty)| device.ends_with(&pretty))
}

impl Known {
    pub fn read(rest: &toml::Table) -> Self {
        let lights: Vec<LightConfig> = tables(rest, "lights")
            .map(|t| {
                let mut light = entry(t);
                check(&mut light); // for the tidying; unusable ones count too
                light
            })
            .collect();
        let taken = lights
            .iter()
            .map(|l| l.id.clone())
            .chain(tables(rest, "light_groups").map(|t| text(t, "id")))
            .collect();
        // A layout that can't be read stops the companion: there is no board to fill.
        let cards = crate::light_layout::of_rest(rest).map_or(0, |mut layout| {
            let usable = usable(&self::lights(rest).0).0;
            layout.retain_lights(&|id| usable.iter().any(|l| l.id == id));
            layout.shown_count()
        });
        Self {
            lights,
            taken,
            cards,
        }
    }

    /// The entry that is this light, if there is one.
    pub fn find(&self, heard: &Heard) -> Option<SetUp> {
        let first = |kind: &str, is: &dyn Fn(&LightConfig) -> bool| {
            let found = self.lights.iter().find(|l| l.kind == kind && is(l))?;
            Some(if found.id.is_empty() {
                "?".to_string()
            } else {
                found.id.clone()
            })
        };
        match *heard {
            Heard::Bluetooth { address } => {
                let address = spelled(address);
                first("govee-ble", &|l| spelled(&l.address) == address)
                    .map(SetUp::Same)
                    .or_else(|| {
                        first("govee", &|l| same_light(&l.device, &address)).map(SetUp::OverLan)
                    })
            }
            Heard::Lan { ip, device } => {
                let device = normalize_device(device);
                first("govee", &|l| !device.is_empty() && l.device == device)
                    .map(SetUp::Same)
                    .or_else(|| {
                        first("govee", &|l| l.device.is_empty() && l.ip == ip).map(SetUp::ByIp)
                    })
                    .or_else(|| {
                        first("govee-ble", &|l| same_light(&device, &l.address))
                            .map(SetUp::OverBluetooth)
                    })
            }
        }
    }
}

/// What the board asked a light to do: the part of a light action after `<id>:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tap {
    Toggle,
    On,
    Off,
    /// Brightness, 1-100.
    Bri(u8),
    Rgb(u8, u8, u8),
    Kelvin(u16),
    /// An Apple Home scene button.
    Run,
}

/// A parsed action: either a `tap`, or `scene:<id>` (the id is only ever looked up in the
/// light's own scene list, never acted on as it is). Kept apart from `Tap`, which is `Copy`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub tap: Option<Tap>,
    /// `scene:<scene id>`: a Govee light (cloud scenes) or a Bluetooth light (built-in ones).
    pub scene: Option<String>,
    /// `show` (Some(true)) or `hide` (Some(false)): a change to the board's layout, which no
    /// light kind sees (`Lights` handles it).
    pub visible: Option<bool>,
}

/// ASCII digits only (`str::parse` on "²" would be refused anyway, but "+5" must not pass).
fn digits(arg: &str, max_len: usize) -> Option<u32> {
    (!arg.is_empty() && arg.len() <= max_len && arg.bytes().all(|b| b.is_ascii_digit()))
        .then(|| arg.parse().ok())
        .flatten()
}

/// `toggle`, `on`, `off`, `bri:<0-100>`, `run`, `rgb:RRGGBB`, `ct:<kelvin>` or `scene:<id>`.
/// Anything else is `None`: nothing is done with it. The only place the grammar is read.
pub fn parse_request(rest: &str) -> Option<Request> {
    let (verb, arg) = rest.split_once(':').unwrap_or((rest, ""));
    let tap = |t| {
        Some(Request {
            tap: Some(t),
            scene: None,
            visible: None,
        })
    };
    match verb {
        "hide" | "show" => (!rest.contains(':')).then_some(Request {
            tap: None,
            scene: None,
            visible: Some(verb == "show"),
        }),
        "toggle" | "on" | "off" | "run" => {
            if rest.contains(':') {
                return None; // "toggle:1", "off:now"
            }
            tap(match verb {
                "toggle" => Tap::Toggle,
                "on" => Tap::On,
                "off" => Tap::Off,
                _ => Tap::Run,
            })
        }
        "bri" => tap(Tap::Bri(digits(arg, 3)?.clamp(1, 100) as u8)),
        "rgb" => {
            let hex = |i: usize| u8::from_str_radix(arg.get(i..i + 2)?, 16).ok();
            if arg.len() != 6 || !arg.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            tap(Tap::Rgb(hex(0)?, hex(2)?, hex(4)?))
        }
        "ct" => {
            let k = digits(arg, 5)?;
            (u32::from(KELVIN_MIN)..=u32::from(KELVIN_MAX))
                .contains(&k)
                .then(|| u16::try_from(k).ok())
                .flatten()
                .and_then(|k| tap(Tap::Kelvin(k)))
        }
        "scene" => Some(Request {
            tap: None,
            scene: Some(arg.to_string()),
            visible: None,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse;

    fn tap(rest: &str) -> Option<Tap> {
        parse_request(rest).and_then(|r| r.tap)
    }

    #[test]
    fn what_the_board_can_ask_a_light() {
        for (rest, want) in [
            ("toggle", Tap::Toggle),
            ("on", Tap::On),
            ("off", Tap::Off),
            ("run", Tap::Run),
            ("bri:40", Tap::Bri(40)),
            ("bri:0", Tap::Bri(1)), // clamped to 1-100
            ("bri:999", Tap::Bri(100)),
            ("rgb:ff7a00", Tap::Rgb(255, 122, 0)),
            ("rgb:FF7A00", Tap::Rgb(255, 122, 0)),
            ("ct:2000", Tap::Kelvin(2000)),
            ("ct:9000", Tap::Kelvin(9000)),
        ] {
            assert_eq!(tap(rest), Some(want), "{rest}");
        }
        let scene = parse_request("scene:s1a2b3c").unwrap();
        assert_eq!((scene.tap, scene.scene.as_deref()), (None, Some("s1a2b3c")));
        assert_eq!(parse_request("scene:").unwrap().scene.as_deref(), Some(""));
    }

    #[test]
    fn hide_and_show_take_no_argument() {
        for (rest, visible) in [("hide", false), ("show", true)] {
            let r = parse_request(rest).unwrap();
            assert_eq!((r.tap, r.scene, r.visible), (None, None, Some(visible)));
        }
        for rest in ["hide:1", "show:now", "Hide", "hide "] {
            assert_eq!(parse_request(rest), None, "{rest:?}");
        }
        assert_eq!(parse_request("on").unwrap().visible, None);
    }

    #[test]
    fn what_it_cannot() {
        for rest in [
            "",
            "dance",
            "off:now",
            "toggle:1",
            "run:anything",
            "run:",
            "bri:",
            "bri:1000",
            "bri:-1",
            "bri:+5",
            "bri:4.5",
            "bri:²",
            "bri:٣",
            "rgb:GG0000",
            "rgb:FF7A0",
            "rgb:#FF7A00",
            "rgb:",
            "rgb:FF7A000",
            "rgb:ÿÿÿ",
            "ct:1999",
            "ct:9001",
            "ct:",
            "ct:²⁷⁰⁰",
            "ct:270000",
            "ct:+2700",
        ] {
            assert_eq!(parse_request(rest), None, "{rest:?}");
        }
    }

    #[test]
    fn a_lights_ip_is_on_the_home_network() {
        let why = |ip: &str| {
            check(&mut LightConfig {
                kind: "govee".into(),
                ip: ip.into(),
                ..LightConfig::default()
            })
        };
        for ok in ["10.0.0.2", "172.31.0.9", "192.168.1.5", "169.254.3.4"] {
            assert_eq!(why(ok), None, "{ok}");
        }
        for bad in [
            "8.8.8.8",
            "100.64.0.1",
            "172.32.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "239.255.255.250",
            "fe80::1",
            "::1",
        ] {
            assert!(
                why(bad).is_some_and(|w| w.contains("home network")),
                "{bad}"
            );
        }
    }

    #[test]
    fn check_applies_each_kinds_rules_and_tidies() {
        let light = |kind: &str, set: &dyn Fn(&mut LightConfig)| {
            let mut c = LightConfig {
                id: "x".into(),
                kind: kind.into(),
                ..LightConfig::default()
            };
            set(&mut c);
            let why = check(&mut c);
            (c, why)
        };
        let (c, why) = light("govee", &|c| c.device = " 1f-80-c5 ".into());
        assert_eq!((c.device.as_str(), why), ("1F:80:C5", None));
        assert_eq!(light("govee", &|c| c.ip = "10.0.0.2".into()).1, None);
        assert_eq!(
            light("govee", &|c| c.ip = "lamp.local".into()).1.as_deref(),
            Some("its ip is not an address")
        );
        assert_eq!(light("govee", &|_| {}).1.as_deref(), Some(MISSING_SETTINGS));
        assert_eq!(normalize_device(" 1f-80-c5 "), "1F:80:C5");
        let (c, why) = light("govee-ble", &|c| c.address = "a4c138123456".into());
        assert_eq!((c.address.as_str(), why), ("A4:C1:38:12:34:56", None));
        assert!(
            light("govee-ble", &|c| c.address = "nope".into())
                .1
                .unwrap()
                .contains("Bluetooth")
        );
        assert_eq!(
            light("govee-ble", &|_| {}).1.as_deref(),
            Some(MISSING_SETTINGS)
        );
        assert_eq!(light("apple", &|c| c.shortcut = "Scene".into()).1, None);
        assert_eq!(
            light("apple", &|c| {
                c.on = "a".into();
                c.off = "b".into()
            })
            .1,
            None
        );
        assert_eq!(
            light("apple", &|c| c.on = "a".into()).1.as_deref(),
            Some(MISSING_SETTINGS)
        );
        assert!(
            light("hue", &|c| c.ip = "10.0.0.3".into())
                .1
                .unwrap()
                .contains("\"hue\"")
        );
    }

    #[test]
    fn bluetooth_addresses_are_read_in_their_three_spellings() {
        for s in [
            "a4:c1:38:12:34:56",
            "A4-C1-38-12-34-56",
            "a4c138123456",
            " A4:C1:38:12:34:56 ",
        ] {
            assert_eq!(
                bluetooth_address(s),
                Some((0xA4C1_3812_3456, "A4:C1:38:12:34:56".into())),
                "{s}"
            );
        }
        for s in [
            "",
            "A4:C1:38:12:34",
            "A4:C1:38:12:34:5G",
            "A4:C138:12:34:56",
            "A4C1:38:12:34:56:",
            "A4:C1:38:12:34:56:78",
        ] {
            assert_eq!(bluetooth_address(s), None, "{s}");
        }
    }

    #[test]
    fn usable_keeps_what_check_passes_and_names_the_rest() {
        let cfg = parse("[[lights]]\nid = \"a\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n[[lights]]\nid = \"b\"\nkind = \"govee\"\nip = \"x\"\n").unwrap();
        let (ok, why) = usable(&lights(&cfg.rest).0);
        assert_eq!(ok.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["a"]);
        assert_eq!(why, ["light b: its ip is not an address"]);
    }

    fn known(text: &str) -> Known {
        Known::read(&parse(text).unwrap().rest)
    }

    #[test]
    fn a_heard_light_is_found_however_its_entry_is_written() {
        let found = Known::read(
            &r#"
[[lights]]
id = "lan"
kind = "govee"
device = "1f-80-a4:c1:38:00:00:01"
[[lights]]
id = "ip"
kind = "govee"
ip = "192.168.1.20"
[[lights]]
id = "strip"
kind = "govee-ble"
address = "A4C138123456"
[[lights]]
id = 7
kind = "govee"
device = "AA:07"
ip = "not an address"
[[lights]]
kind = "govee"
device = "AA:08"
"#
            .parse()
            .unwrap(),
        );
        let lan = |device| found.find(&Heard::Lan { ip: "", device });
        let ble = |address| found.find(&Heard::Bluetooth { address });
        assert_eq!(
            lan("1F:80:A4:C1:38:00:00:01"),
            Some(SetUp::Same("lan".into()))
        );
        assert_eq!(
            found.find(&Heard::Lan {
                ip: "192.168.1.20",
                device: "CC:DD"
            }),
            Some(SetUp::ByIp("ip".into()))
        );
        assert_eq!(ble("a4:c1:38:12:34:56"), Some(SetUp::Same("strip".into())));
        // one light, two ways to reach it: its device id ends with its Bluetooth address
        assert_eq!(ble("A4:C1:38:00:00:01"), Some(SetUp::OverLan("lan".into())));
        assert_eq!(
            lan("1F:80:A4:C1:38:12:34:56"),
            Some(SetUp::OverBluetooth("strip".into()))
        );
        // entries the companion leaves out are still that light
        assert_eq!(lan("AA:07"), Some(SetUp::Same("7".into())));
        assert_eq!(lan("AA:08"), Some(SetUp::Same("?".into())), "it has no id");
        assert_eq!(lan("AA:09"), None);
        assert_eq!(ble("A4:C1:38:12:34:57"), None);
        assert_eq!(known("").find(&Heard::Lan { ip: "", device: "" }), None);
    }

    #[test]
    fn a_broken_bluetooth_address_does_not_hide_a_new_light() {
        let found = known("[[lights]]\nid = \"b\"\nkind = \"govee-ble\"\naddress = \"56\"\n");
        let device = "1F:80:A4:C1:38:12:34:56";
        assert_eq!(found.find(&Heard::Lan { ip: "", device }), None);
    }

    #[test]
    fn taken_ids_are_those_of_every_entry_and_cards_those_the_board_shows() {
        let long = "x".repeat(24);
        let k = known(&format!(
            r#"
[[lights]]
id = "a"
kind = "govee"
ip = "10.0.0.1"
[[lights]]
id = "b"
kind = "govee"
ip = "10.0.0.2"
[[lights]]
id = "c"
kind = "govee"
ip = "10.0.0.3"
[[lights]]
id = "broken"
kind = "govee"
ip = "lamp"
[[lights]]
id = "{long}"
kind = "govee"
ip = "10.0.0.4"
[[light_groups]]
id = "g"
members = ["a", "b"]
[light_board]
hidden = ["c"]
"#
        ));
        assert_eq!(k.taken, ["a", "b", "c", "broken", long.as_str(), "g"]);
        assert_eq!(k.cards, 1, "only the group is on the board");
    }

    #[test]
    fn config_reads_pythons_fields() {
        let cfg = parse(
            r#"
[[lights]]
id = "desk"
name = "Desk lamp"
kind = "govee"
device = "1F:80:C5:32:32:36:72:4E"
scenes = ["Sunrise", "Aurora"]

[[lights]]
id = "tv"
kind = "govee"
ip = "192.168.1.50"
sku = "H6076"

[[lights]]
id = "bed"
kind = "apple"
on = "Bed on"
off = "Bed off"
"#,
        )
        .unwrap();
        let (list, skipped) = lights(&cfg.rest);
        assert!(skipped.is_empty());
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].device, "1F:80:C5:32:32:36:72:4E");
        assert_eq!(list[0].scenes, ["Sunrise", "Aurora"]);
        assert_eq!(list[1].name, "tv", "name defaults to the id");
        assert_eq!(
            (list[1].ip.as_str(), list[1].sku.as_str()),
            ("192.168.1.50", "H6076")
        );
        assert_eq!(
            (list[2].on.as_str(), list[2].off.as_str()),
            ("Bed on", "Bed off")
        );
        assert!(!list[2].is_scene());
    }

    #[test]
    fn lights_the_board_drops_are_left_out_with_a_reason() {
        let toml: String = [
            ("a".repeat(23), "n1"),
            ("a".repeat(24), "n2"),
            ("é".repeat(12), "n3"),
            // a C1 control character (U+0085), written as TOML's escape
            ("desk\\u0085".to_string(), "n4"),
        ]
        .iter()
            .map(|(id, name)| format!("[[lights]]\nid = \"{id}\"\nname = \"{name}\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n"))
            .collect();
        let (list, skipped) = lights(&parse(&toml).unwrap().rest);
        assert_eq!(list.len(), 1);
        assert_eq!(skipped.len(), 3);
        assert!(
            skipped[0].contains("light 2") && skipped[0].contains("n2"),
            "{skipped:?}"
        );
        assert!(
            skipped[1].contains("light 3") && skipped[1].contains("n3"),
            "{skipped:?}"
        );
        assert!(
            skipped[2].contains("light 4") && skipped[2].contains("n4"),
            "{skipped:?}"
        );
    }

    #[test]
    fn a_table_with_no_id_is_skipped_not_fatal() {
        let (list, skipped) = lights(&parse("[[lights]]\nkind = \"govee\"\n").unwrap().rest);
        assert!(list.is_empty());
        assert_eq!(skipped.len(), 1);
        assert_eq!(lights(&parse("").unwrap().rest), (vec![], vec![]));
    }

    #[test]
    fn a_scene_button_is_an_apple_light_with_one_shortcut() {
        let (list, _) = lights(
            &parse("[[lights]]\nid = \"m\"\nkind = \"apple\"\nshortcut = \"Movie\"\n")
                .unwrap()
                .rest,
        );
        assert!(list[0].is_scene());
    }
}
