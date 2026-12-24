//! `bureau govee-scan [--add]`: find Govee
//! lights on this network and add them to config.toml.
//!
//! LAN lights are written with their device id, not their address, so the companion keeps finding
//! them when the router hands out a new address. Bluetooth lights are written with their
//! Bluetooth address and model. Entries are only ever appended; nothing already in the file is
//! changed, and nothing is written that the companion couldn't read back.
//!
//! The scan listens on the lights' answer port (4002) for itself alone, so it cannot run while the
//! companion is running (Python's scan shared the port, and the answers were then split between
//! the two). It says so instead of finding nothing.
//!
//! Differences from Python: a light answering from outside the home network is ignored (as the
//! companion ignores it); the scan needs the port to itself; at the end of input the questions
//! are not stopped but each is answered with "skip".

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use bureau_core::board_slots;
use bureau_core::command;
use bureau_core::config::edit::{EditError, IfMissing, edit};
use bureau_core::config::{MAX_CONFIG_BYTES, toml_fault};
use bureau_core::lights::{Heard, Known, MAX_LIGHTS, SetUp};
use bureau_core::text::printable;
use bureau_providers::govee::{
    FoundLight, GOVEE_LISTEN_PORT, Ports, ScanOutcome, normalize_device, scan_lan,
};
use bureau_providers::govee_ble::BleLight;

use crate::console::Console;

/// What to try when no light answered on the network.
pub fn no_lights() -> String {
    format!(
        "no lights answered. In the Govee Home app, open each light's settings and turn on \
LAN Control (not every model has it). If the companion is running, stop it and try \
again: the lights answer on a port it also listens on. Lights without LAN Control: \
try `{}`.",
        command::run("govee-scan --ble")
    )
}

pub const NO_BLE_LIGHTS: &str = "no Govee lights heard over Bluetooth. Is Bluetooth on, and the light powered and \
within a few metres?";
const SCAN_WAIT: Duration = Duration::from_secs(3);

/// A light found by the scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// On the network: the address it answered from, its device id and model.
    Lan {
        ip: String,
        device: String,
        model: String,
    },
    /// Over Bluetooth.
    Ble {
        address: String,
        name: String,
        model: String,
        rssi: i32,
    },
}

impl From<&FoundLight> for Found {
    fn from(l: &FoundLight) -> Self {
        Found::Lan {
            ip: l.ip.to_string(),
            device: l.device.clone(),
            model: l.model.clone(),
        }
    }
}

/// A TOML basic string: a JSON string is one (same escapes, `\uXXXX` included).
fn toml_str(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into())
}

/// An id for a light called `name`: lower-case words joined with `-`, fitted to the board's id slot
/// (`board_slots::ID`; ASCII, so a `-2` suffix is counted too),
/// not one of `taken`.
pub fn make_id(name: &str, taken: &[String]) -> String {
    let mut base = String::new();
    let mut dash = false;
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if dash && !base.is_empty() {
                base.push('-');
            }
            dash = false;
            base.push(c);
        } else {
            dash = true;
        }
    }
    let fit = |base: &str, room: usize| base[..base.len().min(room)].trim_matches('-').to_string();
    let base = fit(&base, board_slots::ID);
    let base = if base.is_empty() {
        "light".into()
    } else {
        base
    };
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id) {
        let suffix = format!("-{n}");
        id = format!("{}{suffix}", fit(&base, board_slots::ID - suffix.len()));
        n += 1;
    }
    id
}

pub fn print_found(found: &[Found], con: &mut dyn Console) {
    for light in found {
        match light {
            Found::Ble {
                address,
                name,
                model,
                rssi,
            } => con.say(&format!(
                "{}  model {:<8} signal {rssi} dBm  ({})",
                printable(address, 64),
                printable(model, 32),
                printable(name, 120)
            )),
            Found::Lan { ip, device, model } => con.say(&format!(
                "{:<16} model {:<8} device {}",
                printable(ip, 64),
                printable(model, 32),
                printable(device, 64)
            )),
        }
    }
    if found.is_empty() {
        con.say(&no_lights());
    }
}

/// What to do about one found light.
enum Verdict {
    /// Already in the file (the line to say).
    Known(String),
    /// The board is full.
    Full(String),
    /// New: its label for the question.
    New(String),
}

fn label_of(light: &Found) -> String {
    match light {
        Found::Ble { address, model, .. } => {
            format!("{} {}", printable(model, 32), printable(address, 64))
        }
        Found::Lan { ip, model, .. } => {
            format!("{} at {}", printable(model, 32), printable(ip, 64))
        }
    }
}

fn heard(light: &Found) -> Heard<'_> {
    match light {
        Found::Ble { address, .. } => Heard::Bluetooth { address },
        Found::Lan { ip, device, .. } => Heard::Lan { ip, device },
    }
}

/// One light against what the file says; `cards` is how many the board would show by now.
fn judge(light: &Found, known: &Known, cards: usize, path: &Path) -> Verdict {
    let label = label_of(light);
    let device = match light {
        Found::Lan { device, .. } => toml_str(&printable(device, 64)),
        Found::Ble { .. } => String::new(),
    };
    match known.find(&heard(light)) {
        Some(SetUp::Same(id)) => Verdict::Known(format!("{label} is already set up as '{id}'")),
        Some(SetUp::OverLan(id)) => Verdict::Known(format!(
            "{label} is already set up as '{id}' over the LAN (better: no Bluetooth needed)"
        )),
        Some(SetUp::OverBluetooth(id)) => Verdict::Known(format!(
            "{label} is already set up as '{id}' over Bluetooth. To use the LAN instead (better), replace its kind and address in {} with\n    kind = \"govee\"\n    device = {device}",
            file_name(path)
        )),
        Some(SetUp::ByIp(id)) => Verdict::Known(format!(
            "{label} is set up as '{id}' by address. Add\n    device = {device}\n  to it in {} so it keeps working if the address changes.",
            file_name(path)
        )),
        None if cards >= MAX_LIGHTS => Verdict::Full(format!(
            "the board shows up to {MAX_LIGHTS} lights; {label} was left out (group some or hide one to make room)"
        )),
        None => Verdict::New(label),
    }
}

/// The file's text, strictly (capped, UTF-8); a file that isn't there yet is empty.
fn read_config(path: &Path) -> Result<String, String> {
    match bureau_core::text::read_capped(path, MAX_CONFIG_BYTES) {
        Some(t) => Ok(t),
        None if !path.exists() => Ok(String::new()),
        None => Err("it is too large, isn't UTF-8 or can't be read".into()),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// Asks for a name for each new light and appends it to config.toml. Returns how many were added.
///
/// The questions come first, with no lock held (a person can take minutes). Then, under the
/// edit lock (in-process mutex plus an OS lock on `config.toml.lock`, which the settings window and
/// the board's hide/show also take), the file is read again and every decision is made again
/// against what it says now, so an edit made while the person typed through one of those is
/// kept. A hand edit in a text editor takes no lock: it is only as safe as the editor's own save.
pub fn add_lights(found: &[Found], path: &Path, con: &mut dyn Console) -> usize {
    if found.is_empty() {
        con.say(&no_lights());
        return 0;
    }
    let cannot = |con: &mut dyn Console, why: &str| {
        con.say(&format!(
            "can't read {}: {why}; nothing was changed",
            path.display()
        ));
    };
    let invalid = |con: &mut dyn Console, why: &str| {
        con.say(&format!(
            "{} isn't valid TOML ({why}); fix it first, nothing was changed",
            path.display()
        ));
    };
    // First look: which lights are news, and what to call them.
    let first = match read_config(path) {
        Ok(t) => t,
        Err(e) => {
            cannot(con, &e);
            return 0;
        }
    };
    if let Err(e) = bureau_core::config::parse(&first) {
        invalid(con, &e.to_string());
        return 0;
    }
    let parsed: toml::Table = first.parse().unwrap_or_default();
    let known = Known::read(&parsed);
    let mut names: HashMap<usize, String> = HashMap::new();
    let mut cards = known.cards;
    for (n, light) in found.iter().enumerate() {
        match judge(light, &known, cards, path) {
            Verdict::Known(line) | Verdict::Full(line) => con.say(&line),
            Verdict::New(label) => {
                let mut name = con
                    .ask(&format!("Name for {label} (Enter to skip): "))
                    .trim()
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                if name.len() > board_slots::LIGHT_NAME {
                    name = board_slots::fit(&name, board_slots::LIGHT_NAME)
                        .trim_end()
                        .to_string();
                    con.say(&format!(
                        "  shortened to '{}' to fit on the board",
                        printable(&name, board_slots::LIGHT_NAME)
                    ));
                }
                names.insert(n, name);
                cards += 1;
            }
        }
    }
    if names.is_empty() {
        con.say("nothing added");
        return 0;
    }

    // Second look, through `config::edit` (under the lock, the file as it is now): every
    // decision is made again, the whole result must load and must not read worse (a new light
    // the board would leave out, such as one whose id doesn't fit), else nothing is written.
    enum Stop {
        NotToml(String),
        Nothing,
    }
    let mut said: Vec<String> = Vec::new();
    let mut added = 0;
    let result = edit(path, IfMissing::Empty, |text| {
        let parsed: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| Stop::NotToml(toml_fault(text, e.message(), e.span())))?;
        let known = Known::read(&parsed);
        let mut taken = known.taken.clone();
        let mut cards = known.cards;
        let mut blocks: Vec<String> = Vec::new();
        for (n, light) in found.iter().enumerate() {
            let Some(name) = names.get(&n) else { continue };
            match judge(light, &known, cards, path) {
                // Someone added it (or filled the board) while the person typed.
                Verdict::Known(line) | Verdict::Full(line) => {
                    said.push(line);
                    continue;
                }
                Verdict::New(_) => {}
            }
            let id = make_id(name, &taken);
            taken.push(id.clone());
            cards += 1;
            let head = format!(
                "[[lights]]\nid = {}\nname = {}\n",
                toml_str(&id),
                toml_str(name)
            );
            blocks.push(match light {
                Found::Ble { model, address, .. } => format!(
                    "{head}kind = \"govee-ble\"\naddress = {}\nsku = {}\n",
                    toml_str(&normalize_device(address)),
                    toml_str(model)
                ),
                Found::Lan { device, .. } => {
                    format!("{head}kind = \"govee\"\ndevice = {}\n", toml_str(device))
                }
            });
        }
        if blocks.is_empty() {
            return Err(Stop::Nothing);
        }
        added = blocks.len();
        let sep = if text.is_empty() || text.ends_with("\n\n") {
            ""
        } else if text.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        Ok(format!("{text}{sep}{}", blocks.join("\n")))
    });
    for line in &said {
        con.say(line);
    }
    match result {
        Ok(_) => {}
        Err(EditError::Change(Stop::Nothing)) => {
            con.say("nothing added");
            return 0;
        }
        Err(EditError::Change(Stop::NotToml(why))) => {
            invalid(con, &why);
            return 0;
        }
        Err(EditError::Io(e)) => {
            con.say(&format!(
                "can't write {}: {e}; nothing was changed",
                path.display()
            ));
            return 0;
        }
        Err(EditError::Invalid(e)) => {
            con.say(&format!(
                "couldn't write a valid {} ({}); nothing was changed",
                file_name(path),
                printable(&e, 200)
            ));
            return 0;
        }
    }
    con.say(&format!(
        "added {added} light{} to {}. Restart the companion to see them on the board.",
        if added > 1 { "s" } else { "" },
        path.display()
    ));
    added
}

/// What the scan did, for `run`.
pub type Scan<'a> = &'a dyn Fn() -> std::io::Result<ScanOutcome>;

/// What the Bluetooth scan did, for `run_ble`: the lights heard, or why it couldn't listen.
pub type BleScan<'a> = &'a dyn Fn() -> Result<Vec<BleLight>, String>;

/// The real Bluetooth scan: listens for `BLE_SCAN_WAIT`. Windows only for now.
pub fn ble_scan() -> Result<Vec<BleLight>, String> {
    bureau_providers::scan_ble_lights(bureau_providers::BLE_SCAN_WAIT)
}

/// The real scan: the multicast address and the lights' answer port.
pub fn lan_scan() -> std::io::Result<ScanOutcome> {
    scan_lan(&Ports::default(), SCAN_WAIT)
}

/// `bureau govee-scan [--add]`: returns the exit code.
pub fn run(add: bool, config_path: &Path, scan: Scan<'_>, con: &mut dyn Console) -> i32 {
    let outcome = match scan() {
        Ok(o) => o,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            eprintln!(
                "couldn't scan for lights: port {GOVEE_LISTEN_PORT} is held by another program, most likely the \
                 running Bureau companion (quit its tray icon, or stop `{}`) and try again",
                command::run("run")
            );
            return 1;
        }
        Err(e) => {
            eprintln!("couldn't scan for lights: {e}");
            return 1;
        }
    };
    if outcome.sent == 0 {
        con.say(
            "no scan went out: this computer has no home-network address to send it from \
             (is it on the network? a VPN adapter is never used)",
        );
    }
    let found: Vec<Found> = outcome.lights.iter().map(Found::from).collect();
    if add {
        add_lights(&found, config_path, con);
    } else {
        print_found(&found, con);
        if !found.is_empty() {
            con.say(&format!(
                "run `{}` to name them and add them to config.toml",
                command::run("govee-scan --add")
            ));
        }
    }
    0
}

impl From<&BleLight> for Found {
    fn from(l: &BleLight) -> Self {
        Found::Ble {
            address: l.address.clone(),
            name: l.name.clone(),
            model: l.model.clone(),
            rssi: l.rssi,
        }
    }
}

/// `bureau govee-scan --ble [--add]`: returns the exit code. Nothing is sent to any light; the
/// scan only listens. `--add` goes through the same safe path as the LAN one (`add_lights`).
pub fn run_ble(add: bool, config_path: &Path, scan: BleScan<'_>, con: &mut dyn Console) -> i32 {
    let lights = match scan() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("couldn't scan for lights: {e}");
            return 1;
        }
    };
    if lights.is_empty() {
        eprintln!("{NO_BLE_LIGHTS}");
        return 1;
    }
    let found: Vec<Found> = lights.iter().map(Found::from).collect();
    if add {
        add_lights(&found, config_path, con);
    } else {
        print_found(&found, con);
        con.say(&format!(
            "run `{}` to name them and add them to config.toml",
            command::run("govee-scan --ble --add")
        ));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;

    fn lan(ip: &str, device: &str, model: &str) -> Found {
        Found::Lan {
            ip: ip.into(),
            device: device.into(),
            model: model.into(),
        }
    }

    fn ble(address: &str, name: &str) -> Found {
        Found::Ble {
            address: address.into(),
            name: name.into(),
            model: "H6102".into(),
            rssi: -50,
        }
    }

    fn lights(path: &Path) -> Vec<toml::Table> {
        let t: toml::Table = std::fs::read_to_string(path).unwrap().parse().unwrap();
        t["lights"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_table().unwrap().clone())
            .collect()
    }

    #[test]
    fn ids_are_short_words_and_never_repeat() {
        assert_eq!(make_id("Desk Lamp!", &[]), "desk-lamp");
        assert_eq!(make_id("Desk Lamp", &["desk-lamp".into()]), "desk-lamp-2");
        assert_eq!(
            make_id("Desk Lamp", &["desk-lamp".into(), "desk-lamp-2".into()]),
            "desk-lamp-3"
        );
        assert_eq!(make_id("!!!", &[]), "light");
        assert_eq!(make_id("é", &[]), "light");
        assert_eq!(make_id(&"a".repeat(40), &[]).len(), 23);
        // What the board keeps is 23 bytes, the suffix included.
        let long = make_id("Living room ceiling lamp one", &[]);
        assert_eq!(long, "living-room-ceiling-lam");
        let second = make_id("Living room ceiling lamp one", std::slice::from_ref(&long));
        assert_eq!(second, "living-room-ceiling-l-2");
        let third = make_id("Living room ceiling lamp one", &[long, second]);
        assert_eq!(third, "living-room-ceiling-l-3");
        assert!(bureau_core::board_slots::takes_id(&third));
        assert_eq!(make_id("  -a--b- ", &[]), "a-b");
    }

    #[test]
    fn found_lights_print_in_columns_and_clean_what_the_network_said() {
        let mut con = Script::default();
        print_found(
            &[
                lan("192.168.1.9", "1F:80:C5", "H6008"),
                lan("10.0.0.2\x1b[2J", "AA:01\r\n", "H6008\x1b"),
                ble("A4:C1:38:00:00:01", "Strip\x1b\r\n"),
            ],
            &mut con,
        );
        let out = con.output();
        assert!(
            out.contains("192.168.1.9      model H6008    device 1F:80:C5"),
            "{out}"
        );
        assert!(out.contains("signal -50 dBm  (Strip)"), "{out}");
        assert!(!out.contains('\x1b') && !out.contains('\r'));
        let mut con = Script::default();
        print_found(&[], &mut con);
        assert!(con.output().contains("LAN Control"));
    }

    #[test]
    fn named_lights_are_appended_and_the_file_still_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let before = "# my notes\n[board]\nhost = \"192.168.1.27\"\n";
        std::fs::write(&path, before).unwrap();
        let mut con = Script::typing(&["Desk lamp", "", "Étagère très très très longue"]);
        let n = add_lights(
            &[
                lan("192.168.1.9", "1F:80:C5:32:32:36:72:4E", "H6008"),
                lan("192.168.1.10", "AA:BB", "H6008"),
                ble("A4:C1:38:12:34:56", "ELK"),
            ],
            &path,
            &mut con,
        );
        assert_eq!(n, 2, "{}", con.output());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(before), "what was there is untouched");
        let list = lights(&path);
        assert_eq!(list[0]["id"].as_str(), Some("desk-lamp"));
        assert_eq!(list[0]["kind"].as_str(), Some("govee"));
        assert_eq!(list[0]["device"].as_str(), Some("1F:80:C5:32:32:36:72:4E"));
        assert!(
            !list[0].contains_key("ip"),
            "by device id, never the address"
        );
        assert_eq!(list[1]["kind"].as_str(), Some("govee-ble"));
        assert_eq!(list[1]["address"].as_str(), Some("A4:C1:38:12:34:56"));
        assert_eq!(list[1]["sku"].as_str(), Some("H6102"));
        assert!(list[1]["name"].as_str().unwrap().len() <= 31);
        assert!(con.output().contains("shortened"), "{}", con.output());
        assert!(
            con.output().contains("added 2 lights to"),
            "{}",
            con.output()
        );
        // The board's own config is still readable by the companion.
        assert!(bureau_core::config::parse(&text).is_ok());
    }

    #[test]
    fn lights_already_set_up_are_not_added_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[[lights]]\nid = \"a\"\nkind = \"govee\"\ndevice = \"1f-80-c5:32:32:36:72:4e\"\n\
             [[lights]]\nid = \"b\"\nkind = \"govee\"\nip = \"192.168.1.20\"\n\
             [[lights]]\nid = \"c\"\nkind = \"govee-ble\"\naddress = \"a4:c1:38:00:00:01\"\n",
        )
        .unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        let mut con = Script::default();
        let n = add_lights(
            &[
                lan("192.168.1.9", "1F:80:C5:32:32:36:72:4E", "H6008"),
                lan("192.168.1.20", "CC:DD", "H6008"),
                ble("A4:C1:38:00:00:01", "x"),
                ble("C5:32:32:36:72:4E", "y"),
            ],
            &path,
            &mut con,
        );
        assert_eq!(n, 0);
        let out = con.output();
        assert!(out.contains("already set up as 'a'"), "{out}");
        assert!(
            out.contains("set up as 'b' by address") && out.contains("device = \"CC:DD\""),
            "{out}"
        );
        assert!(out.contains("already set up as 'c'"), "{out}");
        assert!(out.contains("as 'a' over the LAN"), "{out}");
        assert!(out.contains("nothing added"), "{out}");
        assert!(con.asked.is_empty(), "nobody was asked about a known light");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    /// However the person wrote it, as long as the companion reads it (`lights::check`).
    #[test]
    fn a_light_written_another_way_the_companion_reads_is_not_offered_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for address in ["A4C138123456", "a4-c1-38-12-34-56", " a4:c1:38:12:34:56 "] {
            std::fs::write(
                &path,
                format!(
                    "[[lights]]\nid = \"strip\"\nkind = \"govee-ble\"\naddress = \"{address}\"\n"
                ),
            )
            .unwrap();
            let mut con = Script::typing(&["Again"]);
            let found = [ble("A4:C1:38:12:34:56", "x")];
            assert_eq!(add_lights(&found, &path, &mut con), 0, "{address}");
            assert!(con.asked.is_empty(), "{address}: {:?}", con.asked);
            assert!(con.output().contains("already set up as 'strip'"));
        }
    }

    /// The limit is the board's cards, not the file's lights: a group is one card, a hidden light
    /// none.
    #[test]
    fn lights_in_groups_or_hidden_leave_room_for_more() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut text = String::new();
        for n in 0..MAX_LIGHTS + 1 {
            text.push_str(&format!(
                "[[lights]]\nid = \"l{n}\"\nkind = \"apple\"\nshortcut = \"s\"\n"
            ));
        }
        text.push_str(
            "[[light_groups]]\nid = \"g\"\nmembers = [\"l0\", \"l1\"]\n\
             [light_board]\nhidden = [\"l2\"]\n",
        );
        std::fs::write(&path, &text).unwrap(); // 7 lights, 5 cards
        let mut con = Script::typing(&["New", "One too many"]);
        let found = [lan("10.0.0.1", "AA:01", "H"), lan("10.0.0.2", "AA:02", "H")];
        assert_eq!(add_lights(&found, &path, &mut con), 1, "{}", con.output());
        assert!(
            con.output().contains("the board shows up to 6 lights"),
            "{}",
            con.output()
        );
        let cfg = bureau_core::config::load(dir.path()).unwrap();
        let layout = bureau_core::light_layout::of_rest(&cfg.rest).unwrap();
        assert!(
            layout.shown().iter().any(|e| e.id == "new"),
            "the new light has a card: {:?}",
            layout.shown()
        );
    }

    #[test]
    fn nothing_is_written_to_a_file_that_is_not_toml_or_when_full() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[board\nhost =").unwrap();
        let mut con = Script::typing(&["x"]);
        assert_eq!(
            add_lights(&[lan("10.0.0.1", "AA", "H")], &path, &mut con),
            0
        );
        assert!(
            con.output().contains("isn't valid TOML"),
            "{}",
            con.output()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[board\nhost =");

        let mut six = String::new();
        for n in 0..MAX_LIGHTS {
            six.push_str(&format!(
                "[[lights]]\nid = \"l{n}\"\nkind = \"apple\"\nshortcut = \"s\"\n"
            ));
        }
        std::fs::write(&path, &six).unwrap();
        let mut con = Script::typing(&["x"]);
        assert_eq!(
            add_lights(&[lan("10.0.0.1", "AA", "H")], &path, &mut con),
            0
        );
        assert!(
            con.output().contains("the board shows up to 6 lights"),
            "{}",
            con.output()
        );
        assert!(con.asked.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), six);
    }

    #[test]
    fn a_light_named_like_a_group_gets_another_id_and_the_file_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[[lights]]\nid = \"a\"\nname = \"A\"\nkind = \"apple\"\nshortcut = \"s\"\n\
             [[light_groups]]\nid = \"desk\"\nname = \"Desk\"\nmembers = [\"a\"]\n",
        )
        .unwrap();
        let mut con = Script::typing(&["Desk"]);
        assert_eq!(
            add_lights(&[lan("10.0.0.1", "AA:01", "H")], &path, &mut con),
            1,
            "{}",
            con.output()
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(lights(&path)[1]["id"].as_str(), Some("desk-2"));
        assert!(bureau_core::config::parse(&text).is_ok());
    }

    /// Plays the person, and edits the file while they "type".
    struct Meddler {
        inner: Script,
        path: std::path::PathBuf,
        edit: Option<String>,
    }

    impl Console for Meddler {
        fn ask(&mut self, prompt: &str) -> String {
            if let Some(edit) = self.edit.take() {
                let mut text = std::fs::read_to_string(&self.path).unwrap();
                text.push_str(&edit);
                std::fs::write(&self.path, text).unwrap();
            }
            self.inner.ask(prompt)
        }
        fn say(&mut self, line: &str) {
            self.inner.say(line);
        }
        fn progress(&mut self, text: &str) {
            self.inner.progress(text);
        }
    }

    #[test]
    fn an_edit_made_while_the_person_types_survives_and_ids_are_redone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[board]\nhost = \"192.168.1.27\"\n").unwrap();
        let mut con = Meddler {
            inner: Script::typing(&["Desk", "Other"]),
            path: path.clone(),
            edit: Some("# kept\n[[lights]]\nid = \"desk\"\nname = \"Mine\"\nkind = \"apple\"\nshortcut = \"s\"\n"
                .into()),
        };
        // A light called "desk" is written by hand during the first question.
        let n = add_lights(
            &[lan("10.0.0.1", "AA:01", "H"), lan("10.0.0.2", "AA:02", "H")],
            &path,
            &mut con,
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# kept"), "{text}");
        assert_eq!(n, 2, "{}", con.inner.output());
        assert!(bureau_core::config::parse(&text).is_ok(), "{text}");
        let ids: Vec<String> = lights(&path)
            .iter()
            .map(|l| l["id"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ids[0], "desk", "the hand-written light is first: {ids:?}");
        assert!(ids.iter().any(|i| i == "desk-2"), "{ids:?}");
    }

    #[test]
    fn a_light_added_by_hand_while_the_person_types_is_not_added_twice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "").unwrap();
        let mut con = Meddler {
            inner: Script::typing(&["Desk"]),
            path: path.clone(),
            edit: Some("[[lights]]\nid = \"mine\"\nkind = \"govee\"\ndevice = \"AA:01\"\n".into()),
        };
        assert_eq!(
            add_lights(&[lan("10.0.0.1", "AA:01", "H")], &path, &mut con),
            0
        );
        assert_eq!(lights(&path).len(), 1);
        assert!(
            con.inner.output().contains("already set up as 'mine'"),
            "{}",
            con.inner.output()
        );
    }

    #[test]
    fn a_new_config_file_is_made_and_a_name_with_quotes_survives() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("config.toml");
        let mut con = Script::typing(&["Kid's \"lamp\"\\"]);
        assert_eq!(
            add_lights(&[lan("10.0.0.1", "AA:01", "H")], &path, &mut con),
            1
        );
        let list = lights(&path);
        assert_eq!(list[0]["name"].as_str(), Some("Kid's \"lamp\"\\"));
        // Running again with the same light says it is known.
        let mut con = Script::default();
        assert_eq!(
            add_lights(&[lan("10.0.0.1", "AA:01", "H")], &path, &mut con),
            0
        );
        assert!(con.output().contains("already set up"));
    }

    #[test]
    fn the_scan_prints_or_adds_and_names_the_port_trouble() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let ok = || {
            Ok(ScanOutcome {
                lights: vec![FoundLight {
                    ip: "192.168.1.9".parse().unwrap(),
                    device: "1F:80".into(),
                    model: "H6008".into(),
                }],
                sent: 2,
            })
        };
        let mut con = Script::default();
        assert_eq!(run(false, &path, &ok, &mut con), 0);
        assert!(con.output().contains("192.168.1.9"), "{}", con.output());
        assert!(con.output().contains("run `bureau govee-scan --add`"));
        assert!(!path.exists(), "a plain scan writes nothing");

        let mut con = Script::typing(&["Desk"]);
        assert_eq!(run(true, &path, &ok, &mut con), 0);
        assert_eq!(lights(&path)[0]["id"].as_str(), Some("desk"));

        let none = || {
            Ok(ScanOutcome {
                lights: vec![],
                sent: 0,
            })
        };
        let mut con = Script::default();
        assert_eq!(run(false, &path, &none, &mut con), 0);
        assert!(
            con.output().contains("no scan went out"),
            "{}",
            con.output()
        );
        assert!(con.output().contains("LAN Control"));

        let held = || Err(std::io::Error::from(std::io::ErrorKind::AddrInUse));
        let mut con = Script::default();
        assert_eq!(run(false, &path, &held, &mut con), 1);
        let other = || Err(std::io::Error::other("no route"));
        assert_eq!(run(true, &path, &other, &mut con), 1);
        assert!(con.said.is_empty());
    }

    fn heard_light(address: &str, name: &str, model: &str) -> BleLight {
        BleLight {
            address: address.into(),
            name: name.into(),
            model: model.into(),
            rssi: -48,
        }
    }

    #[test]
    fn the_ble_scan_prints_or_adds_with_address_and_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let ok = || {
            Ok(vec![heard_light(
                "A4:C1:38:12:34:56",
                "ihoment_H6159_1A2B",
                "H6159",
            )])
        };
        let mut con = Script::default();
        assert_eq!(run_ble(false, &path, &ok, &mut con), 0);
        let out = con.output();
        assert!(
            out.contains("A4:C1:38:12:34:56  model H6159    signal -48 dBm  (ihoment_H6159_1A2B)"),
            "{out}"
        );
        assert!(out.contains("run `bureau govee-scan --ble --add`"), "{out}");
        assert!(!path.exists(), "a plain scan writes nothing");

        let mut con = Script::typing(&["Strip"]);
        assert_eq!(run_ble(true, &path, &ok, &mut con), 0);
        let l = &lights(&path)[0];
        assert_eq!(l["kind"].as_str(), Some("govee-ble"));
        assert_eq!(l["address"].as_str(), Some("A4:C1:38:12:34:56"));
        assert_eq!(l["sku"].as_str(), Some("H6159"));
        // Again: it is already there, nothing more is asked or written.
        let mut con = Script::default();
        assert_eq!(run_ble(true, &path, &ok, &mut con), 0);
        assert!(con.output().contains("already set up"), "{}", con.output());
        assert_eq!(lights(&path).len(), 1);
    }

    #[test]
    fn the_ble_scan_names_its_trouble_and_exits_1() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut con = Script::default();
        let none = || Ok(vec![]);
        assert_eq!(run_ble(false, &path, &none, &mut con), 1);
        let off = || Err("Bluetooth is off or has no adapter".to_string());
        assert_eq!(run_ble(true, &path, &off, &mut con), 1);
        assert!(con.said.is_empty() && !path.exists());
    }
}
