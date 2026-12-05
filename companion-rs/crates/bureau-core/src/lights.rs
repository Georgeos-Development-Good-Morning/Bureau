//! The lights `config.toml` defines (`[[lights]]`, read exactly as Python's config.py does, so
//! one file serves both companions) and the grammar of what the board may ask a light to do
//! (lights.py `parse_tap`). Pure: nothing here touches the network.

use crate::text::printable;

/// Cards on the board: PROTOCOL.md `lights`.
pub const MAX_LIGHTS: usize = 6;
/// The whites the board can ask for (Govee's LAN range).
pub const KELVIN_MIN: u16 = 2000;
pub const KELVIN_MAX: u16 = 9000;
/// PROTOCOL.md: an id the board keeps is at most this many bytes of UTF-8.
pub const ID_MAX_BYTES: usize = 23;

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

/// Whether the board keeps this id: at most 23 bytes of UTF-8, no control characters.
pub fn board_can_send_id(id: &str) -> bool {
    id.len() <= ID_MAX_BYTES && !id.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7F)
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
        let id = text(t, "id");
        if !t.contains_key("id") || id.is_empty() {
            skipped.push(format!("light {n}: it has no id; it is left out"));
            continue;
        }
        if !board_can_send_id(&id) {
            // The board drops such a light (PROTOCOL.md, `lights`), so it would never show.
            skipped.push(format!(
                "light {n} ({}): its id is over 23 bytes or has control characters, which the board drops; it is left out",
                printable(&format!("{:?}", text(t, "name")), 64)
            ));
            continue;
        }
        out.push(LightConfig {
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
        });
    }
    (out, skipped)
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
        "toggle" | "on" | "off" => {
            if rest.contains(':') {
                return None; // "toggle:1", "off:now"
            }
            tap(match verb {
                "toggle" => Tap::Toggle,
                "on" => Tap::On,
                _ => Tap::Off,
            })
        }
        "run" => tap(Tap::Run),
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
    fn run_ignores_what_follows_it_as_python_does() {
        assert_eq!(tap("run:anything"), Some(Tap::Run));
    }

    #[test]
    fn the_id_rule_is_bytes_not_characters() {
        assert!(board_can_send_id(&"a".repeat(23)));
        assert!(!board_can_send_id(&"a".repeat(24)));
        assert!(!board_can_send_id(&"é".repeat(12))); // 12 characters, 24 bytes
        assert!(!board_can_send_id("desk\nlamp"));
        assert!(!board_can_send_id("a\u{7f}"));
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
        let toml: String = [("a".repeat(23), "n1"), ("a".repeat(24), "n2"), ("é".repeat(12), "n3")]
            .iter()
            .map(|(id, name)| format!("[[lights]]\nid = \"{id}\"\nname = \"{name}\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n"))
            .collect();
        let (list, skipped) = lights(&parse(&toml).unwrap().rest);
        assert_eq!(list.len(), 1);
        assert_eq!(skipped.len(), 2);
        assert!(
            skipped[0].contains("light 2") && skipped[0].contains("n2"),
            "{skipped:?}"
        );
        assert!(
            skipped[1].contains("light 3") && skipped[1].contains("n3"),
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
