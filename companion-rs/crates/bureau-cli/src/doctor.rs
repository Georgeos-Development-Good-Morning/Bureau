//! `bureau doctor`: what this computer has, without printing any secret.

use std::path::Path;

use bureau_core::config::Config;
use bureau_core::keyring::CredentialStore;
use bureau_core::lock::{InstanceLock, LOCK_NAME};
use bureau_core::secrets::{SECRETS, Secrets, Source};
use bureau_core::shortcuts::{Shortcut, ShortcutKind, shortcuts};
use bureau_core::text::printable;
use bureau_core::tls::{fingerprint, load_cert};
use bureau_providers::shortcut::unquoted_path_with_space;
use bureau_providers::{NowPlaying, Stats, system_stats_sources};

pub fn doctor(dir: &Path, cfg: &Config) -> std::process::ExitCode {
    println!(
        "Bureau {} ({} {})",
        env!("CARGO_PKG_VERSION"),
        crate::os_name(),
        std::env::consts::ARCH
    );
    println!("Config      {}", printable(&dir.display().to_string(), 260));
    println!(
        "Board       {} (encrypted port {})",
        printable(&cfg.board.host, 253),
        cfg.board.tls_port
    );
    match load_cert(dir) {
        Ok(Some((_, der))) => println!("Certificate pinned, fingerprint {}", fingerprint(&der)),
        Ok(None) => println!("Certificate none saved: pair this computer"),
        Err(e) => println!("Certificate {e}"),
    }
    match bureau_core::link::BoardLink::new(dir, &cfg.board).credentials() {
        Ok(_) => println!("Sign-in     ready (token matches the pinned certificate)"),
        Err(e) => println!("Sign-in     {e}"),
    }
    match bureau_core::keyring_service() {
        Ok(service) if service != bureau_core::secrets::KEYRING_SERVICE => println!(
            "Keychain    service {} (BUREAU_KEYRING_SERVICE), not the real one",
            printable(&service, 64)
        ),
        Ok(_) => {}
        Err(why) => println!("Keychain    {why}; no keychain is used"),
    }
    println!("Secrets");
    for line in secret_lines(&bureau_core::secrets::system()) {
        println!("{line}");
    }
    let lock_held = match InstanceLock::acquire(&dir.join(LOCK_NAME)) {
        Ok(Some(_)) => {
            println!("Companion   not running");
            false
        }
        Ok(None) => {
            println!("Companion   running (companion.lock is held)");
            true
        }
        Err(e) => {
            println!("Companion   {e}");
            false
        }
    };
    for id in risky_commands(&shortcuts(cfg)) {
        println!(
            "Shortcuts   warning: command shortcut {} runs an unquoted path with a space; quote the program",
            printable(&id, 32)
        );
    }
    for line in config_lines(cfg) {
        println!("{line}");
    }
    for line in lights_lines(cfg, cfg!(windows)) {
        println!("{line}");
    }
    let now = bureau_core::board_info::unix_now();
    let (board, diag) = crate::doctor_warnings::board_lines(dir, now);
    for line in board {
        println!("{line}");
    }
    for line in crate::doctor_warnings::warnings(
        cfg,
        diag.as_ref(),
        lock_held,
        &crate::doctor_warnings::System,
        now,
    ) {
        println!("{line}");
    }
    for line in claude_lines(dir, cfg) {
        println!("{line}");
    }
    for line in claude_hook_lines(&crate::claude_setup::settings_path()) {
        println!("{line}");
    }
    readings();
    media();
    std::process::ExitCode::SUCCESS
}

/// The `Secrets` lines: where each secret comes from (the variable beats the keychain), as the
/// secrets module finds it. Only a variable's or a keychain target's name, never a value.
fn secret_lines<S: CredentialStore>(secrets: &Secrets<S>) -> Vec<String> {
    if !secrets.has_keychain() {
        return vec!["  no keychain support on this OS yet: use the environment variables".into()];
    }
    SECRETS
        .iter()
        .map(|s| {
            let state = match secrets.source(s) {
                Ok(Source::Env(var)) => format!("from ${var}"),
                Ok(Source::Keychain(target)) => {
                    format!("found (Credential Manager: {})", printable(&target, 128))
                }
                Ok(Source::Missing) => "missing".into(),
                Err(e) => format!("unreadable: {e}"),
            };
            format!("  {:<14} {state}", s.label)
        })
        .collect()
}

/// What the section readers had to say about config.toml outside the lights (which have their
/// own lines): a feature a bad value turned off, an entry left out.
fn config_lines(cfg: &Config) -> Vec<String> {
    let mut notes = Vec::new();
    cfg.github(&mut notes);
    cfg.transit(&mut notes);
    cfg.sites(&mut notes);
    notes
        .iter()
        .map(|n| format!("Config      warning: {}", printable(n, 200)))
        .collect()
}

/// The `Lights` lines: what is configured and how each light is reached. Nothing is sent to the
/// network (no scan) and no Bluetooth is touched: `doctor` must not wake lights or answer for the
/// running companion. `bluetooth`: this build drives Bluetooth lights on this OS.
fn lights_lines(cfg: &Config, bluetooth: bool) -> Vec<String> {
    let (list, skipped) = cfg.lights();
    if list.is_empty() && skipped.is_empty() {
        return vec!["Lights      none configured".into()];
    }
    let mut out = Vec::new();
    for c in &list {
        // The settings' rules are the companion's own (`lights::check`); what this build can
        // reach is said on top.
        let mut c = c.clone();
        let how = match bureau_core::lights::check(&mut c) {
            Some(why) => format!("not usable: {why}"),
            None => match c.kind.as_str() {
                "govee" if !c.ip.is_empty() => format!("Govee at {}", printable(&c.ip, 45)),
                "govee" => "Govee, found by device id with a scan".into(),
                "govee-ble" if bluetooth => format!("Govee over Bluetooth at {}", c.address),
                "govee-ble" => "Govee over Bluetooth: not supported on this OS yet".into(),
                _ => "Apple Home: not supported by this build yet".into(),
            },
        };
        out.push(format!("Lights      {}: {how}", printable(&c.id, 32)));
    }
    for why in &skipped {
        out.push(format!("Lights      warning: {}", printable(why, 160)));
    }
    if bureau_core::lights::usable(&list)
        .0
        .iter()
        .any(|c| c.kind == "govee" && c.ip.is_empty())
    {
        let mine = bureau_providers::govee::local_ipv4s();
        out.push(format!(
            "Lights      the scan goes out from {}",
            if mine.is_empty() {
                "no home-network address (nothing will be found)".into()
            } else {
                mine.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ));
        out.push(
            "Lights      a VPN such as Tailscale can capture multicast: if a light stays unreachable, give it an ip in config.toml"
                .into(),
        );
    }
    out
}

/// The `Claude` lines: whether the hooks have a spool to write to, and what is waiting in it,
/// without reading it away.
fn claude_lines(dir: &Path, cfg: &Config) -> Vec<String> {
    use bureau_core::claude_tracker::{ClaudeConfig, NoFocus, Tracker};
    let claude = ClaudeConfig::from_config(&cfg.rest, dir);
    if !claude.enabled {
        return vec!["Claude      off ([claude] enabled = true in config.toml turns it on)".into()];
    }
    let tracker = Tracker::new(claude, std::sync::Arc::new(NoFocus));
    tracker
        .doctor(bureau_core::claude::now_seconds())
        .into_iter()
        .map(|(k, v)| format!("Claude      {k}: {v}"))
        .collect()
}

/// Whether Claude Code's settings.json has Bureau's hooks and status line (read only).
fn claude_hook_lines(settings: &Path) -> Vec<String> {
    use crate::claude_setup::{EVENTS, status};
    let st = status(settings);
    let missing: Vec<&str> = EVENTS
        .into_iter()
        .filter(|e| !st.hooks.contains(e))
        .collect();
    vec![
        format!(
            "Claude      Claude Code settings.json: {}",
            printable(&st.settings, 64)
        ),
        format!(
            "Claude      hooks installed: {}{}",
            if st.hooks.is_empty() {
                "none".to_string()
            } else {
                st.hooks.join(", ")
            },
            if missing.is_empty() {
                String::new()
            } else {
                format!(
                    " (missing: {}; run `bureau claude-setup`)",
                    missing.join(", ")
                )
            }
        ),
        format!("Claude      status line: {}", st.statusline),
    ]
}

/// Ids of `command` shortcuts whose program is an unquoted path with spaces (never the target).
fn risky_commands(list: &[Shortcut]) -> Vec<String> {
    list.iter()
        .filter(|s| s.kind == ShortcutKind::Command && unquoted_path_with_space(&s.target))
        .map(|s| s.id.clone())
        .collect()
}

/// What this computer reports, with one sample of each value. Two reads a second apart, as the
/// rates (CPU, network, GPU) need a first sample to compare with.
fn readings() {
    let mut sources = system_stats_sources();
    let caps: Vec<_> = sources
        .iter()
        .flat_map(|s| s.provider.capabilities())
        .collect();
    println!(
        "Readings    {}",
        if caps.is_empty() {
            "none on this OS yet".into()
        } else {
            caps.join(", ")
        }
    );
    let mut stats = Stats::default();
    for round in 0..2 {
        if round == 1 {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        for source in &mut sources {
            // A source that can't read shows as unknown ("—"), as it would on the board.
            stats.merge(source.provider.read());
        }
    }
    let n = |v: Option<f64>, unit: &str| v.map_or_else(|| "—".into(), |v| format!("{v:.1}{unit}"));
    let w = |v: Option<u64>, unit: &str| v.map_or_else(|| "—".into(), |v| format!("{v}{unit}"));
    if let Some(cpu) = stats.cpu {
        println!("  CPU         {}", n(cpu.load, " %"));
    }
    if let Some(ram) = stats.ram {
        println!(
            "  RAM         {} / {}",
            w(ram.used_mb, ""),
            w(ram.total_mb, " MB")
        );
    }
    if let Some(d) = stats.disk {
        println!(
            "  Disk        {} / {}",
            n(d.used_gb, ""),
            n(d.total_gb, " GB")
        );
    }
    if let Some(net) = stats.net {
        println!(
            "  Network     up {}, down {}",
            n(net.up_kbps, " kbit/s"),
            n(net.down_kbps, " kbit/s")
        );
    }
    if let Some(g) = stats.gpu {
        println!(
            "  GPU         load {}, memory {} / {}, temperature {}",
            n(g.load, " %"),
            w(g.vram_used_mb, ""),
            w(g.vram_total_mb, " MB"),
            n(g.temp, " °C")
        );
    }
    for (cap, what) in [
        ("stats.disk", "disk"),
        ("stats.net", "network"),
        ("stats.gpu", "GPU"),
    ] {
        if !caps.contains(&cap) {
            println!("  {what:<11} not available on this computer (hidden on the board)");
        }
    }
}

/// What is playing (read once), so a wrong player or an empty reading is visible without the board.
fn media() {
    let Some(provider) = bureau_providers::system_media() else {
        println!("Media       not supported on this OS yet");
        return;
    };
    // Through a poller with a limit: a wedged media service must not hang `bureau doctor`.
    let mut poller = bureau_core::poller::Poller::new("media", move || provider.now_playing());
    match poller.poll(bureau_providers::media::MEDIA_TIMEOUT) {
        Ok(np) => println!("{}", media_line(&np)),
        Err(e) => println!("Media       no answer ({})", printable(&e, 96)),
    }
}

/// The `Media` line. Title, artist and app name are set by whatever app is playing, so they are
/// cleaned (no escape sequences, no line breaks) and clipped before they reach the terminal.
fn media_line(np: &NowPlaying) -> String {
    match (np.title.as_deref(), np.artist.as_deref()) {
        (Some(title), artist) => format!(
            "Media       {} — {} ({}{})",
            printable(artist.unwrap_or("?"), 96),
            printable(title, 96),
            if np.playing { "playing" } else { "paused" },
            np.app
                .as_deref()
                .map(|a| format!(", {}", printable(a, 32)))
                .unwrap_or_default()
        ),
        (None, _) => "Media       nothing playing".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lights_lines_name_ids_and_kinds_and_explain_the_multicast_trap() {
        let cfg = bureau_core::config::parse(
            "[[lights]]
id = \"desk\"
kind = \"govee\"
device = \"AA:BB\"
             [[lights]]
id = \"tv\"
kind = \"govee\"
ip = \"192.168.2.40\"
             [[lights]]
id = \"s\"
kind = \"govee-ble\"
address = \"a4:c1:38:12:34:56\"
",
        )
        .unwrap();
        let text = lights_lines(&cfg, false).join(
            "
",
        );
        assert!(text.contains("desk: Govee, found by device id"), "{text}");
        assert!(text.contains("tv: Govee at 192.168.2.40"), "{text}");
        assert!(text.contains("Bluetooth: not supported"), "{text}");
        // Where Bluetooth lights work, the address is shown in its one form; a bad one is flagged.
        let on = lights_lines(&cfg, true).join(
            "
",
        );
        assert!(
            on.contains("s: Govee over Bluetooth at A4:C1:38:12:34:56"),
            "{on}"
        );
        let bad = bureau_core::config::parse(
            "[[lights]]
id = \"s\"
kind = \"govee-ble\"
address = \"A4:C1\"
",
        )
        .unwrap();
        let bad = lights_lines(&bad, true).join(
            "
",
        );
        assert!(
            bad.contains("not a Bluetooth address") && bad.contains("not usable"),
            "{bad}"
        );
        assert!(text.contains("Tailscale"), "{text}");
        let none = bureau_core::config::parse("").unwrap();
        assert_eq!(lights_lines(&none, false), ["Lights      none configured"]);
        // Lights set up by address alone are never scanned for: no multicast note.
        let ip_only = bureau_core::config::parse(
            "[[lights]]
id = \"tv\"
kind = \"govee\"
ip = \"10.0.0.2\"
",
        )
        .unwrap();
        assert!(
            !lights_lines(&ip_only, false)
                .join(
                    "
"
                )
                .contains("Tailscale")
        );
    }

    /// doctor says a light is usable exactly when the companion uses it (`lights::check`, which
    /// each kind's `claim` calls): a bad address is "not usable" here, not "Govee at ...".
    #[test]
    fn the_lights_lines_follow_the_companions_own_rules() {
        let cfg = bureau_core::config::parse(
            "[[lights]]\nid = \"tv\"\nkind = \"govee\"\nip = \"lamp.local\"\n[[lights]]\nid = \"x\"\nkind = \"hue\"\n[[lights]]\nid = \"a\"\nkind = \"apple\"\n[[lights]]\nid = \"b\"\nkind = \"apple\"\nshortcut = \"Bed\"\n",
        )
        .unwrap();
        let lines = lights_lines(&cfg, true);
        assert_eq!(
            lines,
            [
                "Lights      tv: not usable: its ip is not an address",
                "Lights      x: not usable: its kind \"hue\" is not govee, govee-ble or apple",
                &format!(
                    "Lights      a: not usable: {}",
                    bureau_core::lights::MISSING_SETTINGS
                ),
                "Lights      b: Apple Home: not supported by this build yet",
            ]
        );
        let usable: Vec<String> = bureau_core::lights::usable(&cfg.lights().0)
            .0
            .into_iter()
            .map(|l| l.id)
            .collect();
        assert_eq!(usable, ["b"], "the same verdicts");
    }

    #[test]
    fn the_config_lines_carry_the_section_notes() {
        let cfg = bureau_core::config::parse(
            "[transit_app]\nhours = \"whenever\"\n[github]\nrepos = [\"x\"]\n",
        )
        .unwrap();
        let lines = config_lines(&cfg);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines.iter().all(|l| l.starts_with("Config      warning: ")));
        assert!(config_lines(&bureau_core::config::parse("").unwrap()).is_empty());
    }

    #[test]
    fn the_secrets_lines_say_where_each_comes_from_and_never_a_value() {
        use bureau_core::keyring::{Keyring, MemoryStore};
        let k = Keyring::new(MemoryStore::default(), "bureau");
        k.set("github-token", "SENTINEL-KC").unwrap();
        k.set("stm-api-key", "   ").unwrap();
        let env = |n: &str| match n {
            "BUREAU_GOVEE_KEY" => Some(" SENTINEL-ENV ".to_string()),
            "BUREAU_TRANSIT_KEY" => Some("  ".to_string()),
            _ => None,
        };
        let text = secret_lines(&Secrets::new(Some(k), env)).join("\n");
        assert!(
            text.contains("GitHub token   found (Credential Manager:"),
            "{text}"
        );
        assert!(
            text.contains("Govee API key  from $BUREAU_GOVEE_KEY"),
            "{text}"
        );
        assert!(
            text.contains("STM key        missing"),
            "only spaces: {text}"
        );
        assert!(
            text.contains("Transit key    missing"),
            "only spaces: {text}"
        );
        assert!(!text.contains("SENTINEL"), "{text}");
        let none: Secrets<MemoryStore> = Secrets::new(None, |_| None);
        assert!(secret_lines(&none)[0].contains("no keychain support"));
    }

    #[test]
    fn the_hook_lines_say_what_claude_code_has_and_what_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let none = claude_hook_lines(&path).join(
            "
",
        );
        assert!(none.contains("settings.json: not found"), "{none}");
        assert!(
            none.contains("hooks installed: none (missing: SessionStart"),
            "{none}"
        );
        let (hook, stat) = crate::claude_setup::commands(Path::new("/x/bureau-cli"), false);
        let (merged, _) = crate::claude_setup::merge(&serde_json::json!({}), &hook, &stat).unwrap();
        std::fs::write(&path, merged.to_string()).unwrap();
        let all = claude_hook_lines(&path).join(
            "
",
        );
        assert!(all.contains("settings.json: found"), "{all}");
        assert!(all.contains("Stop") && !all.contains("missing"), "{all}");
        assert!(all.contains("status line: bureau"), "{all}");
    }

    #[test]
    fn doctor_names_risky_command_shortcuts_by_id_only() {
        let mk = |id: &str, kind, target: &str| Shortcut {
            id: id.into(),
            label: id.into(),
            kind,
            target: target.into(),
            icon: String::new(),
        };
        let list = [
            mk(
                "bad",
                ShortcutKind::Command,
                r"C:\Program Files\X\x.exe --a",
            ),
            mk(
                "good",
                ShortcutKind::Command,
                r#""C:\Program Files\X\x.exe" --a"#,
            ),
            mk("app", ShortcutKind::App, r"C:\Program Files\X\x.exe"),
        ];
        assert_eq!(risky_commands(&list), ["bad"]);
    }

    #[test]
    fn media_text_from_the_player_cannot_move_the_cursor_or_forge_lines() {
        let np = NowPlaying {
            playing: true,
            title: Some("Song\x1b[2J\r\nSign-in     ready".into()),
            artist: Some("Band\x1b]0;owned\x07".into()),
            app: Some("App\r\nMedia       fake".into()),
            ..NowPlaying::default()
        };
        let line = media_line(&np);
        assert!(!line.contains('\x1b') && !line.contains('\r') && !line.contains('\n'));
        assert!(!line.contains('\x07'));
        assert!(line.contains("Song"), "{line}");
        let long = NowPlaying {
            title: Some("x".repeat(500)),
            ..np
        };
        assert!(media_line(&long).len() < 200);
    }
}
