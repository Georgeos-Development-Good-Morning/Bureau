//! What `bureau doctor` asks the operating system, read only: which programs run, and which
//! network adapter multicast leaves through. Windows through its own API (Toolhelp and the IP
//! helper), Linux through /proc; elsewhere nothing is known (None), and doctor says nothing.
//!
//! Nothing here sends a packet or changes anything.

use std::net::Ipv4Addr;

/// A running program: its process id and its file name as the OS gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    /// Its command line (the program's own path first) where the OS lets us read it cheaply
    /// (Linux); None elsewhere.
    pub args: Option<Vec<String>>,
}

/// A network adapter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Interface {
    /// Its name (Windows: the one in Network Connections, "Tailscale"; Linux: "tailscale0").
    pub alias: String,
    /// The driver's description ("Tailscale Tunnel"); empty where there is none.
    pub description: String,
    /// IANA `ifType` (131 = tunnel, 23 = PPP); 0 when not known.
    pub if_type: u32,
}

/// IANA ifType of a tunnel and of a PPP link: what VPN clients often install.
const IF_TYPE_TUNNEL: u32 = 131;
const IF_TYPE_PPP: u32 = 23;

/// Names of VPN software's adapters, lower case. A match is a guess, never proof.
const VPN_WORDS: [&str; 17] = [
    "tailscale",
    "wireguard",
    "wintun",
    "vpn",
    "tap-windows",
    "zerotier",
    "nordlynx",
    "mullvad",
    "proton",
    "anyconnect",
    "globalprotect",
    "fortinet",
    "pulse secure",
    "hamachi",
    "cloudflare warp",
    "tunnelbear",
    "expressvpn",
];

/// Linux and macOS names of tunnel devices (`tailscale0`, `wg0`, `tun0`, `utun3`, `ppp0`).
const VPN_PREFIXES: [&str; 7] = ["tailscale", "wg", "tun", "tap", "utun", "ppp", "zt"];

impl Interface {
    /// Does this look like a VPN adapter (by name, or by being a tunnel/PPP link)?
    pub fn looks_like_vpn(&self) -> bool {
        let alias = self.alias.to_lowercase();
        let text = format!("{alias} {}", self.description.to_lowercase());
        self.if_type == IF_TYPE_TUNNEL
            || self.if_type == IF_TYPE_PPP
            || VPN_WORDS.iter().any(|w| text.contains(w))
            || VPN_PREFIXES.iter().any(|p| {
                alias
                    .strip_prefix(p)
                    .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
            })
    }
}

/// The programs running now, or None where this OS can't say.
pub fn processes() -> Option<Vec<Process>> {
    #[cfg(windows)]
    {
        crate::windows::sysinfo::processes()
    }
    #[cfg(target_os = "linux")]
    {
        processes_in(std::path::Path::new("/proc"))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

/// The adapter the OS would send a packet to the multicast group `group` through, or None when
/// it can't say.
pub fn multicast_interface(group: Ipv4Addr) -> Option<Interface> {
    #[cfg(windows)]
    {
        crate::windows::sysinfo::interface_for(group)
    }
    #[cfg(target_os = "linux")]
    {
        let table = std::fs::read_to_string("/proc/net/route").ok()?;
        route_interface(&table, group).map(|alias| Interface {
            alias,
            ..Interface::default()
        })
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = group;
        None
    }
}

/// Linux: the numbered folders of a /proc, each with the name in `comm`.
pub fn processes_in(proc: &std::path::Path) -> Option<Vec<Process>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(proc).ok()?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        if let Ok(name) = std::fs::read_to_string(entry.path().join("comm")) {
            // NUL-separated; empty for a kernel thread or a process we may not look into.
            let args = std::fs::read(entry.path().join("cmdline"))
                .ok()
                .filter(|b| !b.is_empty())
                .map(|b| {
                    b.split(|&c| c == 0)
                        .filter(|a| !a.is_empty())
                        .map(|a| String::from_utf8_lossy(a).into_owned())
                        .collect()
                });
            out.push(Process {
                pid,
                name: name.trim_end().to_string(),
                args,
            });
        }
    }
    Some(out)
}

/// Linux: `/proc/net/route` (hex, little-endian addresses) -> the interface of the most specific
/// route that holds `dest`, ties going to the lowest metric.
pub fn route_interface(table: &str, dest: Ipv4Addr) -> Option<String> {
    let dest = u32::from_le_bytes(dest.octets());
    let mut best: Option<(u32, u32, &str)> = None; // (prefix length, metric, interface)
    for line in table.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let [iface, net, _gw, flags, _r, _u, metric, mask, ..] = f[..] else {
            continue;
        };
        let (Ok(net), Ok(mask), Ok(flags), Ok(metric)) = (
            u32::from_str_radix(net, 16),
            u32::from_str_radix(mask, 16),
            u32::from_str_radix(flags, 16),
            metric.parse::<u32>(),
        ) else {
            continue;
        };
        if flags & 1 == 0 || dest & mask != net & mask {
            continue; // not up, or not this destination
        }
        let candidate = (mask.count_ones(), metric, iface);
        let better = best
            .is_none_or(|(len, m, _)| candidate.0 > len || (candidate.0 == len && candidate.1 < m));
        if better {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, iface)| iface.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(alias: &str, description: &str, if_type: u32) -> Interface {
        Interface {
            alias: alias.into(),
            description: description.into(),
            if_type,
        }
    }

    #[test]
    fn vpn_adapters_are_told_from_home_ones_by_name_and_type() {
        assert!(named("Tailscale", "Tailscale Tunnel", 6).looks_like_vpn());
        assert!(named("Ethernet 3", "TAP-Windows Adapter V9", 6).looks_like_vpn());
        assert!(named("WireGuard Tunnel", "", 6).looks_like_vpn());
        assert!(named("Local", "Some Client", 131).looks_like_vpn());
        assert!(named("Corp", "Cisco AnyConnect Secure Mobility Client", 6).looks_like_vpn());
        assert!(named("tailscale0", "", 0).looks_like_vpn());
        assert!(named("wg0", "", 0).looks_like_vpn());
        assert!(named("utun3", "", 0).looks_like_vpn());
        assert!(!named("Wi-Fi", "Intel(R) Wi-Fi 6E AX211 160MHz", 71).looks_like_vpn());
        assert!(!named("Ethernet", "Realtek PCIe GbE Family Controller", 6).looks_like_vpn());
        assert!(!named("eth0", "", 0).looks_like_vpn());
        assert!(!named("wlan0", "", 0).looks_like_vpn());
        assert!(!named("vEthernet (WSL)", "Hyper-V Virtual Ethernet Adapter", 6).looks_like_vpn());
    }

    const ROUTES: &str =
        "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
eth0\t00000000\t0102A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0
eth0\t0002A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0
tailscale0\t000000E0\t00000000\t0001\t0\t0\t0\t000000F0\t0\t0\t0
down0\t000000E0\t00000000\t0000\t0\t0\t0\t000000FF\t0\t0\t0
";

    #[test]
    fn the_linux_route_table_picks_the_most_specific_up_route() {
        let group = Ipv4Addr::new(239, 255, 255, 250);
        assert_eq!(
            route_interface(ROUTES, group).as_deref(),
            Some("tailscale0")
        );
        // Without the multicast route, the default one.
        let no_multicast: String = ROUTES
            .lines()
            .filter(|l| !l.starts_with("tailscale0"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            route_interface(&no_multicast, group).as_deref(),
            Some("eth0")
        );
        assert_eq!(route_interface("", group), None);
        assert_eq!(route_interface("junk\nmore junk here\n", group), None);
    }

    #[test]
    fn processes_are_the_numbered_folders_with_a_name() {
        let dir = tempfile::tempdir().unwrap();
        for (pid, name) in [("12", "bureau\n"), ("300", "Bureau.exe\n")] {
            std::fs::create_dir(dir.path().join(pid)).unwrap();
            std::fs::write(dir.path().join(pid).join("comm"), name).unwrap();
        }
        std::fs::write(
            dir.path().join("12").join("cmdline"),
            b"/opt/bureau\0run\0--x\0",
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("self")).unwrap();
        std::fs::create_dir(dir.path().join("77")).unwrap(); // gone before its name was read
        let mut got = processes_in(dir.path()).unwrap();
        got.sort_by_key(|p| p.pid);
        assert_eq!(
            got,
            [
                Process {
                    pid: 12,
                    name: "bureau".into(),
                    args: Some(vec!["/opt/bureau".into(), "run".into(), "--x".into()])
                },
                Process {
                    pid: 300,
                    name: "Bureau.exe".into(),
                    args: None
                }
            ]
        );
        assert!(processes_in(&dir.path().join("missing")).is_none());
    }
}
