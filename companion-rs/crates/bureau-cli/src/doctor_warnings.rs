//! The warnings `bureau doctor` gives about today's real problems (GitHub issue #10):
//!
//! - two companions on this computer (the lock is held and more than one Bureau program runs);
//! - the board's last saved `diag` reported a Wi-Fi signal below -67 dBm;
//! - multicast would leave through a VPN adapter (Tailscale with a lower interface metric) while
//!   Govee lights are configured that are found by scanning for their device id.
//!
//! The decisions are plain functions of what was read (the config, `board-diag.json`, the list of
//! programs, the adapter), so they are tested without a VPN or a second companion. Reading the
//! computer is `bureau_providers::sysinfo`: read only, nothing is sent or changed.

use std::net::IpAddr;
use std::path::Path;

use bureau_core::board_info;
use bureau_core::command;
use bureau_core::config::Config;
use bureau_core::text::printable;
use bureau_providers::sysinfo::{Interface, Process};
use serde_json::{Map, Value};

/// A Wi-Fi signal weaker than this (dBm) is a warning.
pub const WEAK_DBM: i64 = -67;

/// What the computer can be asked.
pub trait Host {
    fn processes(&self) -> Option<Vec<Process>>;
    fn multicast_interface(&self) -> Option<Interface>;
    /// This program's own process id (never counted as another companion).
    fn own_pid(&self) -> u32;
}

/// The real computer.
pub struct System;

impl Host for System {
    fn processes(&self) -> Option<Vec<Process>> {
        bureau_providers::sysinfo::processes()
    }

    fn multicast_interface(&self) -> Option<Interface> {
        match bureau_providers::govee::GOVEE_SCAN.ip() {
            IpAddr::V4(group) => bureau_providers::sysinfo::multicast_interface(group),
            IpAddr::V6(_) => None,
        }
    }

    fn own_pid(&self) -> u32 {
        std::process::id()
    }
}

/// Is this a companion: the tray app (`Bureau.exe`) or `bureau run` (no subcommand means run).
/// Not `bureau-cli.exe`, which runs for a moment at a time (the Claude hooks). Where the command
/// line can't be read (Windows) `Bureau.exe` and `bureau.exe` both count, in any case (issue
/// #10's pair); where it can, `bureau doctor`/`screenshot`/... from a terminal does not, and
/// global options before the subcommand (`--host X`, `--port N`) are skipped.
fn is_companion(p: &Process) -> bool {
    match &p.args {
        Some(args) => {
            p.name.eq_ignore_ascii_case("bureau")
                && matches!(subcommand(args).as_deref(), None | Some("run"))
        }
        None => p.name.eq_ignore_ascii_case("bureau.exe"),
    }
}

/// The first argument after the program that isn't a global option (as `claude_command` reads).
fn subcommand(args: &[String]) -> Option<String> {
    let mut rest = args.iter().skip(1);
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--host" | "--port" => {
                rest.next();
            }
            a if a.starts_with("--host=") || a.starts_with("--port=") => {}
            a => return Some(a.to_string()),
        }
    }
    None
}

/// Two companions: `lock_held` (another process holds companion.lock) and more than one other
/// Bureau program is running. Only one can hold the board's one connection, and the other
/// replaces it each time, so the board flickers between them.
pub fn two_companions(
    lock_held: bool,
    processes: Option<&[Process]>,
    own_pid: u32,
) -> Option<String> {
    let others: Vec<u32> = processes?
        .iter()
        .filter(|p| p.pid != own_pid && is_companion(p))
        .map(|p| p.pid)
        .collect();
    if !lock_held || others.len() < 2 {
        return None;
    }
    let ids: Vec<String> = others.iter().map(u32::to_string).collect();
    Some(format!(
        "Companion   warning: {} Bureau programs are running (process ids {}) and companion.lock is held: \
         two companions on one board keep replacing each other. Quit one (the tray icon's Quit, or end `{}`).",
        others.len(),
        ids.join(", "),
        command::run("run")
    ))
}

/// How long ago, as "5 min", "2 h", "3 d".
fn ago(secs: i64) -> String {
    match secs.max(0) {
        s if s < 90 => format!("{s} s"),
        s if s < 90 * 60 => format!("{} min", s / 60),
        s if s < 48 * 3600 => format!("{} h", s / 3600),
        s => format!("{} d", s / 86400),
    }
}

/// A weak signal in the board's last saved report (`board-diag.json`).
pub fn weak_signal(diag: &Map<String, Value>, now: f64) -> Option<String> {
    let rssi = diag.get("rssi").and_then(Value::as_i64)?;
    if rssi >= WEAK_DBM {
        return None;
    }
    let when = diag
        .get("received_at")
        .and_then(Value::as_f64)
        .map_or_else(String::new, |at| {
            format!(", reported {} ago", ago((now - at) as i64))
        });
    Some(format!(
        "Board       warning: Wi-Fi signal is {rssi} dBm{when}, weaker than {WEAK_DBM} dBm: expect dropouts and \
         a slow connection; move the board or the router closer, or add an access point."
    ))
}

/// Govee lights found by scanning (a device id, no `ip`) are configured and multicast would leave
/// through a VPN-looking adapter. Bureau scans from each home-network address, so it usually
/// still finds them; this says why, and what to do when one doesn't answer.
pub fn vpn_multicast(cfg: &Config, adapter: Option<&Interface>) -> Option<String> {
    let adapter = adapter.filter(|a| a.looks_like_vpn())?;
    let (lights, _) = bureau_core::lights::lights(&cfg.rest);
    if !lights.iter().any(|l| l.kind == "govee" && l.ip.is_empty()) {
        return None;
    }
    let name = printable(&adapter.alias, 64);
    let what = if adapter.description.is_empty() || adapter.description == adapter.alias {
        format!("\"{name}\"")
    } else {
        format!("\"{name}\" ({})", printable(&adapter.description, 64))
    };
    Some(format!(
        "Lights      warning: multicast (the Govee scan) would leave through {what}, which looks like a VPN adapter. \
         Bureau's scan also goes out of each home-network address, so lights are normally still found; if one \
         stays unreachable, give it an ip in config.toml, or raise that adapter's interface metric."
    ))
}

/// The warnings, in the order doctor shows them. `lock_held`: another process holds the
/// companion lock. `diag`: the board's last saved report, if any.
pub fn warnings(
    cfg: &Config,
    diag: Option<&Map<String, Value>>,
    lock_held: bool,
    host: &dyn Host,
    now: f64,
) -> Vec<String> {
    let procs = host.processes();
    [
        two_companions(lock_held, procs.as_deref(), host.own_pid()),
        diag.and_then(|d| weak_signal(d, now)),
        vpn_multicast(cfg, host.multicast_interface().as_ref()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The board's last saved report as doctor shows it (the first three lines of `board-info`),
/// and the report itself for the warnings.
pub fn board_lines(dir: &Path, now: f64) -> (Vec<String>, Option<Map<String, Value>>) {
    let Some(diag) = board_info::read(&board_info::diag_path(dir)) else {
        return (
            vec![format!(
                "Board       no report yet (the companion saves one each minute while connected; see `{}`)",
                command::run("board-info")
            )],
            None,
        );
    };
    let mut lines = vec![format!(
        "Board       last report (`{}` for details):",
        command::run("board-info")
    )];
    lines.extend(
        board_info::describe(&diag, now)
            .into_iter()
            .take(3)
            .map(|l| format!("  {l}")),
    );
    (lines, Some(diag))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn proc(pid: u32, name: &str) -> Process {
        Process {
            pid,
            name: name.into(),
            args: None,
        }
    }

    fn with_args(pid: u32, args: &[&str]) -> Process {
        Process {
            pid,
            name: "bureau".into(),
            args: Some(args.iter().map(|a| a.to_string()).collect()),
        }
    }

    fn diag(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn cfg(text: &str) -> Config {
        bureau_core::config::parse(text).unwrap()
    }

    const BY_DEVICE: &str = "[[lights]]\nid = \"desk\"\nkind = \"govee\"\ndevice = \"AA:BB\"\n";

    fn tailscale() -> Interface {
        Interface {
            alias: "Tailscale".into(),
            description: "Tailscale Tunnel".into(),
            if_type: 6,
        }
    }

    #[test]
    fn two_companions_need_the_lock_held_and_two_other_bureau_programs() {
        let both = [
            proc(10, "Bureau.exe"),
            with_args(20, &["/opt/bureau"]),
            proc(5, "chrome.exe"),
        ];
        let w = two_companions(true, Some(&both), 99).unwrap();
        assert!(
            w.contains("2 Bureau programs") && w.contains("10, 20"),
            "{w}"
        );
        // Doctor itself is not another companion.
        assert_eq!(two_companions(true, Some(&both), 20), None);
        // A normal single companion; the hook program that runs for a moment; no lock held.
        let one = [
            proc(10, "Bureau.exe"),
            proc(11, "bureau-cli.exe"),
            proc(12, "bureau-cli.exe"),
        ];
        assert_eq!(two_companions(true, Some(&one), 99), None);
        assert_eq!(two_companions(false, Some(&both), 99), None);
        // The OS can't list programs: no claim.
        assert_eq!(two_companions(true, None, 99), None);
        // Linux: `bureau` and `bureau run` count; a one-shot command from a terminal does not,
        // nor does a `bureau` whose command line couldn't be read.
        let linux = [
            with_args(1, &["/opt/bureau", "run"]),
            with_args(2, &["bureau"]),
            with_args(3, &["bureau", "doctor"]),
            with_args(4, &["bureau", "screenshot", "--out", "x.png"]),
            proc(6, "bureau"),
        ];
        let w = two_companions(true, Some(&linux), 99).unwrap();
        assert!(w.contains("2 Bureau programs") && w.contains("1, 2"), "{w}");
        // Global options come before the subcommand.
        let flags = [
            with_args(1, &["bureau", "--host", "x", "run"]),
            with_args(2, &["bureau", "--port=1", "--host=y"]),
            with_args(3, &["bureau", "--host", "x", "doctor"]),
        ];
        assert!(two_companions(true, Some(&flags), 99).is_some());
        assert_eq!(two_companions(true, Some(&flags[1..]), 99), None);
        // Windows (no command line): the tray app and a bureau.exe, in any case, are issue #10's
        // pair; the hooks' bureau-cli.exe is not.
        let pair = [proc(1, "Bureau.exe"), proc(2, "bureau.exe")];
        assert!(two_companions(true, Some(&pair), 99).is_some());
        let loud = [proc(1, "BUREAU.EXE"), proc(2, "Bureau.exe")];
        assert!(two_companions(true, Some(&loud), 99).is_some());
        let hook = [proc(1, "Bureau.exe"), proc(2, "bureau-cli.exe")];
        assert_eq!(two_companions(true, Some(&hook), 99), None);
    }

    #[test]
    fn a_weak_signal_is_a_warning_with_its_age_and_a_good_one_is_not() {
        let weak = diag(json!({"rssi": -72, "received_at": 1000}));
        let w = weak_signal(&weak, 1000.0 + 7200.0).unwrap();
        assert!(
            w.contains("-72 dBm") && w.contains("reported 2 h ago") && w.contains("-67"),
            "{w}"
        );
        assert!(
            weak_signal(&diag(json!({"rssi": -72})), 0.0)
                .unwrap()
                .contains("-72 dBm")
        );
        assert!(
            weak_signal(&diag(json!({"rssi": -67})), 0.0).is_none(),
            "the limit itself is fine"
        );
        assert!(weak_signal(&diag(json!({"rssi": -50})), 0.0).is_none());
        assert!(
            weak_signal(&diag(json!({"firmware": "1"})), 0.0).is_none(),
            "no signal reported"
        );
        assert!(weak_signal(&diag(json!({"rssi": "weak"})), 0.0).is_none());
    }

    #[test]
    fn ages_read_in_the_unit_that_fits() {
        assert_eq!(ago(30), "30 s");
        assert_eq!(ago(600), "10 min");
        assert_eq!(ago(7200), "2 h");
        assert_eq!(ago(3 * 86400), "3 d");
        assert_eq!(ago(-5), "0 s");
    }

    #[test]
    fn a_vpn_multicast_route_is_a_warning_only_with_scanned_govee_lights() {
        let c = cfg(BY_DEVICE);
        let w = vpn_multicast(&c, Some(&tailscale())).unwrap();
        assert!(
            w.contains("\"Tailscale\" (Tailscale Tunnel)") && w.contains("an ip in config.toml"),
            "{w}"
        );
        // A home adapter, or none known.
        let wifi = Interface {
            alias: "Wi-Fi".into(),
            description: "Intel(R) Wi-Fi 6E AX211".into(),
            if_type: 71,
        };
        assert!(vpn_multicast(&c, Some(&wifi)).is_none());
        assert!(vpn_multicast(&c, None).is_none());
        // Lights with an address are never scanned for; other kinds don't use multicast.
        let by_ip = cfg("[[lights]]\nid = \"a\"\nkind = \"govee\"\nip = \"192.168.1.5\"\n");
        assert!(vpn_multicast(&by_ip, Some(&tailscale())).is_none());
        let other = cfg("[[lights]]\nid = \"a\"\nkind = \"apple\"\nshortcut = \"x\"\n");
        assert!(vpn_multicast(&other, Some(&tailscale())).is_none());
        assert!(vpn_multicast(&cfg(""), Some(&tailscale())).is_none());
    }

    #[test]
    fn an_adapters_name_cannot_forge_lines() {
        let evil = Interface {
            alias: "VPN\x1b[2J\r\nLights      ok".into(),
            description: "x\r\ny".into(),
            if_type: 6,
        };
        let w = vpn_multicast(&cfg(BY_DEVICE), Some(&evil)).unwrap();
        assert!(
            !w.contains('\x1b') && !w.contains('\n') && !w.contains('\r'),
            "{w:?}"
        );
    }

    struct Fake {
        procs: Option<Vec<Process>>,
        nic: Option<Interface>,
    }

    impl Host for Fake {
        fn processes(&self) -> Option<Vec<Process>> {
            self.procs.clone()
        }
        fn multicast_interface(&self) -> Option<Interface> {
            self.nic.clone()
        }
        fn own_pid(&self) -> u32 {
            1
        }
    }

    #[test]
    fn all_three_come_out_in_order_and_a_healthy_machine_says_nothing() {
        let host = Fake {
            procs: Some(vec![proc(10, "Bureau.exe"), proc(11, "Bureau.exe")]),
            nic: Some(tailscale()),
        };
        let weak = diag(json!({"rssi": -80, "received_at": 0}));
        let all = warnings(&cfg(BY_DEVICE), Some(&weak), true, &host, 60.0);
        assert_eq!(all.len(), 3, "{all:?}");
        assert!(
            all[0].starts_with("Companion")
                && all[1].starts_with("Board")
                && all[2].starts_with("Lights")
        );
        let calm = Fake {
            procs: Some(vec![proc(10, "Bureau.exe")]),
            nic: None,
        };
        let good = diag(json!({"rssi": -50}));
        assert!(warnings(&cfg(BY_DEVICE), Some(&good), true, &calm, 0.0).is_empty());
        assert!(warnings(&cfg(""), None, false, &calm, 0.0).is_empty());
    }

    #[test]
    fn the_board_lines_show_the_last_report_or_say_there_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let (lines, d) = board_lines(dir.path(), 0.0);
        assert!(
            d.is_none() && lines[0].contains("no report yet"),
            "{lines:?}"
        );
        std::fs::write(
            board_info::diag_path(dir.path()),
            r#"{"firmware":"0.3.17","uptime_s":100,"rssi":-61,"received_at":1000}"#,
        )
        .unwrap();
        let (lines, d) = board_lines(dir.path(), 1030.0);
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(
            lines[1].contains("30 s ago") && lines[2].contains("0.3.17"),
            "{lines:?}"
        );
        assert_eq!(d.unwrap()["rssi"], -61);
    }
}
