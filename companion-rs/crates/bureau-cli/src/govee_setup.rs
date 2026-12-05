//! `bureau govee-scan [--add]` (govee_setup.py, and `govee-scan` in __main__.py): find Govee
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

use bureau_core::atomic;
use bureau_core::lights::{ID_MAX_BYTES, MAX_LIGHTS};
use bureau_core::text::{clip_utf8, printable};
use bureau_providers::govee::{
    FoundLight, GOVEE_LISTEN_PORT, Ports, ScanOutcome, normalize_device, scan_lan,
};
use bureau_providers::govee_ble::BleLight;

use crate::console::Console;

pub const NO_LIGHTS: &str = "no lights answered. In the Govee Home app, open each light's settings and turn on \
LAN Control (not every model has it). If the companion is running, stop it and try \
again: the lights answer on a port it also listens on. Lights without LAN Control: \
try `bureau govee-scan --ble`.";
pub const NO_BLE_LIGHTS: &str = "no Govee lights heard over Bluetooth. Is Bluetooth on, and the light powered and \
within a few metres?";
/// The board keeps names up to 31 bytes of UTF-8.
const NAME_BYTES: usize = 31;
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

/// An id for a light called `name`: lower-case words joined with `-`, at most 23 bytes (the board's
/// limit; ASCII, so a `-2` suffix is counted too),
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
    let base = fit(&base, ID_MAX_BYTES);
    let base = if base.is_empty() {
        "light".into()
    } else {
        base
    };
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id) {
        let suffix = format!("-{n}");
        id = format!("{}{suffix}", fit(&base, ID_MAX_BYTES - suffix.len()));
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
        con.say(NO_LIGHTS);
    }
}

fn text_of(t: &toml::Table, key: &str) -> Option<String> {
    match t.get(key)? {
        toml::Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// config.toml is never read deeper than this (the same cap the settings window uses).
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// What the file already says about the lights, as lookups.
struct Known {
    count: usize,
    taken: Vec<String>,
    by_device: HashMap<String, String>,
    by_ip: HashMap<String, String>,
    by_address: HashMap<String, String>,
}

impl Known {
    fn of(parsed: &toml::Table) -> Self {
        let tables = |key: &str| -> Vec<&toml::Table> {
            parsed
                .get(key)
                .and_then(toml::Value::as_array)
                .map(|a| a.iter().filter_map(toml::Value::as_table).collect())
                .unwrap_or_default()
        };
        let existing = tables("lights");
        let id_text = |x: &&toml::Table| match x.get("id") {
            Some(toml::Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        };
        // Light ids and group ids share one namespace: a clash makes the file unreadable.
        let taken: Vec<String> = existing
            .iter()
            .map(id_text)
            .chain(tables("light_groups").iter().map(id_text))
            .collect();
        let id_of = |x: &toml::Table| text_of(x, "id").unwrap_or_else(|| "?".into());
        let kind =
            |x: &toml::Table, k: &str| x.get("kind").and_then(toml::Value::as_str) == Some(k);
        Known {
            count: existing.len(),
            taken,
            by_device: existing
                .iter()
                .filter(|x| kind(x, "govee"))
                .filter_map(|x| Some((normalize_device(&text_of(x, "device")?), id_of(x))))
                .collect(),
            by_ip: existing
                .iter()
                .filter(|x| kind(x, "govee") && text_of(x, "device").is_none())
                .filter_map(|x| Some((text_of(x, "ip")?, id_of(x))))
                .collect(),
            by_address: existing
                .iter()
                .filter(|x| kind(x, "govee-ble"))
                .filter_map(|x| Some((normalize_device(&text_of(x, "address")?), id_of(x))))
                .collect(),
        }
    }
}

/// What to do about one found light.
enum Verdict {
    /// Already in the file (the line to say).
    Known(String),
    /// The file is full.
    Full(String),
    /// New: its label for the question.
    New(String),
}

fn label_of(light: &Found) -> (String, Option<String>) {
    match light {
        Found::Ble { address, model, .. } => (
            format!("{} {}", printable(model, 32), printable(address, 64)),
            Some(normalize_device(address)),
        ),
        Found::Lan { ip, model, .. } => (
            format!("{} at {}", printable(model, 32), printable(ip, 64)),
            None,
        ),
    }
}

/// One light against what the file says; `count` is how many lights the file would hold by now.
fn judge(light: &Found, known: &Known, count: usize, path: &Path) -> Verdict {
    let (label, address) = label_of(light);
    match (light, &address) {
        (Found::Ble { .. }, Some(address)) => {
            if let Some(id) = known.by_address.get(address) {
                return Verdict::Known(format!("{label} is already set up as '{id}'"));
            }
            // A LAN light's device id is two bytes and then its Bluetooth address.
            if let Some(id) = known
                .by_device
                .iter()
                .find(|(dev, _)| dev.ends_with(address.as_str()))
                .map(|(_, id)| id)
            {
                return Verdict::Known(format!(
                    "{label} is already set up as '{id}' over the LAN (better: no Bluetooth needed)"
                ));
            }
        }
        (Found::Lan { ip, device, .. }, _) => {
            if let Some(id) = known.by_device.get(device) {
                return Verdict::Known(format!("{label} is already set up as '{id}'"));
            }
            if let Some(id) = known.by_ip.get(ip) {
                return Verdict::Known(format!(
                    "{label} is set up as '{id}' by address. Add\n    device = {}\n  to it in {} so it keeps working if the address changes.",
                    toml_str(&printable(device, 64)),
                    file_name(path)
                ));
            }
        }
        _ => {}
    }
    if count >= MAX_LIGHTS {
        return Verdict::Full(format!(
            "the board shows up to {MAX_LIGHTS} lights; {label} was left out"
        ));
    }
    Verdict::New(label)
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
        con.say(NO_LIGHTS);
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
    let known = Known::of(&parsed);
    let mut names: HashMap<usize, String> = HashMap::new();
    let mut count = known.count;
    for (n, light) in found.iter().enumerate() {
        match judge(light, &known, count, path) {
            Verdict::Known(line) | Verdict::Full(line) => con.say(&line),
            Verdict::New(label) => {
                let mut name = con
                    .ask(&format!("Name for {label} (Enter to skip): "))
                    .trim()
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                if name.len() > NAME_BYTES {
                    name = clip_utf8(&name, NAME_BYTES).trim_end().to_string();
                    con.say(&format!(
                        "  shortened to '{}' to fit on the board",
                        printable(&name, NAME_BYTES)
                    ));
                }
                names.insert(n, name);
                count += 1;
            }
        }
    }
    if names.is_empty() {
        con.say("nothing added");
        return 0;
    }

    // Second look, under the lock: the file as it is now.
    let _edit = match atomic::config_edit_lock(path) {
        Ok(g) => g,
        Err(e) => {
            con.say(&format!(
                "can't write {}: {e}; nothing was changed",
                path.display()
            ));
            return 0;
        }
    };
    if let Err(e) = atomic::refuse_link(path) {
        con.say(&format!(
            "can't write {}: {e}; nothing was changed",
            path.display()
        ));
        return 0;
    }
    let text = match read_config(path) {
        Ok(t) => t,
        Err(e) => {
            cannot(con, &e);
            return 0;
        }
    };
    let parsed: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            invalid(con, e.message());
            return 0;
        }
    };
    let known = Known::of(&parsed);
    let mut taken = known.taken.clone();
    let mut count = known.count;
    let mut blocks: Vec<String> = Vec::new();
    for (n, light) in found.iter().enumerate() {
        let Some(name) = names.get(&n) else { continue };
        match judge(light, &known, count, path) {
            // Someone added it (or filled the file) while the person typed.
            Verdict::Known(line) | Verdict::Full(line) => {
                con.say(&line);
                continue;
            }
            Verdict::New(_) => {}
        }
        let id = make_id(name, &taken);
        taken.push(id.clone());
        count += 1;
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
        con.say("nothing added");
        return 0;
    }
    let sep = if text.is_empty() || text.ends_with("\n\n") {
        ""
    } else if text.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let new_text = format!("{text}{sep}{}", blocks.join("\n"));
    // Never leave a file the companion can't read: the companion's own check, not just TOML.
    if let Err(e) = bureau_core::config::parse(&new_text) {
        con.say(&format!(
            "couldn't write a valid {} ({e}); nothing was changed",
            file_name(path)
        ));
        return 0;
    }
    // ...and one that shows every light it already showed, plus the new ones: `parse` accepts an
    // entry that `lights()` then leaves out (an id the board would drop), which must not be
    // reported as added.
    let skipped_in = |t: &str| {
        t.parse::<toml::Table>()
            .map_or(0, |t| bureau_core::lights::lights(&t).1.len())
    };
    if skipped_in(&new_text) > skipped_in(&text) {
        con.say(&format!(
            "a new light would be left out of {} (its id doesn't fit the board); nothing was changed",
            file_name(path)
        ));
        return 0;
    }
    if let Err(e) = atomic::write(path, new_text.as_bytes()) {
        con.say(&format!(
            "can't write {}: {e}; nothing was changed",
            path.display()
        ));
        return 0;
    }
    con.say(&format!(
        "added {} light{} to {}. Restart the companion to see them on the board.",
        blocks.len(),
        if blocks.len() > 1 { "s" } else { "" },
        path.display()
    ));
    blocks.len()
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
                 running Bureau companion (quit its tray icon, or stop `bureau run`) and try again"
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
            con.say("run `bureau govee-scan --add` to name them and add them to config.toml");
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
        con.say("run `bureau govee-scan --ble --add` to name them and add them to config.toml");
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
        assert!(bureau_core::lights::board_can_send_id(&third));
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
                ble("32:32:36:72:4E", "y"),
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
