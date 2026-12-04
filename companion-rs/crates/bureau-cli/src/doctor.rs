//! `bureau doctor`: what this computer has, without printing any secret.

use std::path::Path;

use bureau_core::config::Config;
use bureau_core::lock::{InstanceLock, LOCK_NAME};
use bureau_core::secrets::SECRETS;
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
    match bureau_core::credentials::load(dir) {
        Ok(_) => println!("Sign-in     ready (token matches the pinned certificate)"),
        Err(e) => println!("Sign-in     {e}"),
    }
    println!("Secrets");
    match bureau_core::system_keyring() {
        Some(k) => {
            for s in SECRETS {
                let state =
                    if bureau_core::secrets::env_secret(s.env).is_some_and(|v| !v.is_empty()) {
                        format!("from ${}", s.env)
                    } else {
                        // Only the target name is shown, never the value.
                        match k.find(s.keyring_user) {
                            Ok(Some((_, target))) => {
                                format!("found (Credential Manager: {})", printable(&target, 128))
                            }
                            Ok(None) => "missing".into(),
                            Err(e) => format!("unreadable: {e}"),
                        }
                    };
                println!("  {:<14} {state}", s.label);
            }
        }
        None => println!("  no keychain support on this OS yet: use the environment variables"),
    }
    match InstanceLock::acquire(&dir.join(LOCK_NAME)) {
        Ok(Some(_)) => println!("Companion   not running"),
        Ok(None) => println!("Companion   running (companion.lock is held)"),
        Err(e) => println!("Companion   {e}"),
    }
    for id in risky_commands(&shortcuts(cfg)) {
        println!(
            "Shortcuts   warning: command shortcut {} runs an unquoted path with a space; quote the program",
            printable(&id, 32)
        );
    }
    readings();
    media();
    std::process::ExitCode::SUCCESS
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
