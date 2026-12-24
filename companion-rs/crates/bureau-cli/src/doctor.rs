//! `bureau doctor`: what this computer has, without printing any secret.
//!
//! What each integration does, or why it is absent, is the integration's own report
//! (`bureau_runtime::assemble::system_reports`: the companion's decisions, made without building
//! or starting anything); doctor adds only what is not about an integration (the board, the
//! certificate, the secrets, the lock, the system's warnings, the readings) and the live looks
//! that follow a report (what is playing, the Claude spool). `doctor` returns the lines; the
//! caller prints them.

use std::path::Path;

use bureau_core::command;
use bureau_core::config::Config;
use bureau_core::keyring::CredentialStore;
use bureau_core::lock::{InstanceLock, LOCK_NAME};
use bureau_core::secrets::{SECRETS, Secrets, Source};
use bureau_core::text::printable;
use bureau_core::tls::{fingerprint, load_cert};
use bureau_providers::integration::Report;
use bureau_providers::integration::claude::NAME as CLAUDE;
use bureau_providers::integration::media::NAME as MEDIA;
use bureau_providers::{NowPlaying, Stats, system_stats_sources};

pub fn doctor(dir: &Path, cfg: &Config) -> Vec<String> {
    // Opening the OS's providers hardens the process, which on Windows moves the working folder
    // to the system's: a relative config folder ($BUREAU_CONFIG_DIR) must be resolved first.
    let dir = &std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let reports = bureau_runtime::assemble::system_reports(cfg, dir);
    let on = |name: &str| reports.iter().any(|r| r.name == name && r.is_on());
    let (companion, lock_held) = companion_line(dir);
    let now = bureau_core::board_info::unix_now();
    let (board, report) = crate::doctor_warnings::board_lines(dir, now);
    let warnings = crate::doctor_warnings::warnings(
        cfg,
        report.as_ref(),
        lock_held,
        &crate::doctor_warnings::System,
        now,
    );
    let mut claude = if on(CLAUDE) {
        spool_lines(dir, cfg)
    } else {
        Vec::new()
    };
    claude.extend(claude_hook_lines(&crate::claude_setup::settings_path()));
    let media = if on(MEDIA) { media_now() } else { Vec::new() };
    lines(&Sections {
        head: head_lines(dir, cfg),
        secrets: secret_lines(&bureau_core::secrets::system()),
        companion,
        board,
        warnings,
        readings: readings(),
        reports,
        after: vec![(MEDIA, media), (CLAUDE, claude)],
    })
}

/// What doctor found, section by section, before it is laid out.
struct Sections {
    /// The version, the config folder, the board, its certificate, sign-in, the keychain.
    head: Vec<String>,
    secrets: Vec<String>,
    companion: String,
    /// The board's last report.
    board: Vec<String>,
    /// What the system does to the companion (two companions, a weak signal, a VPN).
    warnings: Vec<String>,
    /// This computer's readings (the stats).
    readings: Vec<String>,
    /// Each integration's report, in `hello`'s order.
    reports: Vec<Report>,
    /// Lines that follow an integration's report, by its name.
    after: Vec<(&'static str, Vec<String>)>,
}

/// doctor's output, in its order: what is not about an integration, then the readings, then
/// each integration (its lines, its warnings, what follows it).
fn lines(s: &Sections) -> Vec<String> {
    let mut out = s.head.clone();
    out.push("Secrets".into());
    out.extend(s.secrets.iter().cloned());
    out.push(s.companion.clone());
    out.extend(s.board.iter().cloned());
    out.extend(s.warnings.iter().cloned());
    out.extend(s.readings.iter().cloned());
    for r in &s.reports {
        out.extend(report_lines(r));
        if let Some((_, after)) = s.after.iter().find(|(name, _)| *name == r.name) {
            out.extend(after.iter().cloned());
        }
    }
    out
}

/// One integration's report as doctor's lines: "Lights      desk: Govee at 192.168.2.40".
fn report_lines(r: &Report) -> Vec<String> {
    let lines = r.lines.iter().map(|l| printable(l, 200));
    let warnings = r
        .warnings
        .iter()
        .map(|w| format!("warning: {}", printable(w, 200)));
    lines
        .chain(warnings)
        .map(|l| format!("{:<11} {l}", r.name))
        .collect()
}

fn head_lines(dir: &Path, cfg: &Config) -> Vec<String> {
    let mut out = vec![
        format!(
            "Bureau {} ({} {})",
            env!("CARGO_PKG_VERSION"),
            crate::os_name(),
            std::env::consts::ARCH
        ),
        format!("Config      {}", printable(&dir.display().to_string(), 260)),
        format!(
            "Board       {} (encrypted port {})",
            printable(&cfg.board.host, 253),
            cfg.board.tls_port
        ),
    ];
    out.push(match load_cert(dir) {
        Ok(Some((_, der))) => format!("Certificate pinned, fingerprint {}", fingerprint(&der)),
        Ok(None) => "Certificate none saved: pair this computer".into(),
        Err(e) => format!("Certificate {e}"),
    });
    out.push(
        match bureau_core::link::BoardLink::new(dir, &cfg.board).credentials() {
            Ok(_) => "Sign-in     ready (token matches the pinned certificate)".into(),
            Err(e) => format!("Sign-in     {e}"),
        },
    );
    match bureau_core::keyring_service() {
        Ok(service) if service != bureau_core::secrets::KEYRING_SERVICE => out.push(format!(
            "Keychain    service {} (BUREAU_KEYRING_SERVICE), not the real one",
            printable(&service, 64)
        )),
        Ok(_) => {}
        Err(why) => out.push(format!("Keychain    {why}; no keychain is used")),
    }
    out
}

/// Whether a companion holds the lock (doctor takes it for a moment when none does).
fn companion_line(dir: &Path) -> (String, bool) {
    match InstanceLock::acquire(&dir.join(LOCK_NAME)) {
        Ok(Some(_)) => ("Companion   not running".into(), false),
        Ok(None) => ("Companion   running (companion.lock is held)".into(), true),
        Err(e) => (format!("Companion   {e}"), false),
    }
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

/// What is waiting in the Claude spool, without reading it away (Claude is on).
fn spool_lines(dir: &Path, cfg: &Config) -> Vec<String> {
    use bureau_core::claude_tracker::{ClaudeConfig, NoFocus, Tracker};
    let tracker = Tracker::new(
        ClaudeConfig::from_config(&cfg.rest, dir),
        std::sync::Arc::new(NoFocus),
    );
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
                    " (missing: {}; run `{}`)",
                    missing.join(", "),
                    command::run("claude-setup")
                )
            }
        ),
        format!("Claude      status line: {}", st.statusline),
    ]
}

/// What this computer reports, with one sample of each value. Two reads a second apart, as the
/// rates (CPU, network, GPU) need a first sample to compare with.
fn readings() -> Vec<String> {
    let mut out = Vec::new();
    let mut sources = system_stats_sources();
    let caps: Vec<_> = sources
        .iter()
        .flat_map(|s| s.provider.capabilities())
        .collect();
    out.push(format!(
        "Readings    {}",
        if caps.is_empty() {
            "none on this OS yet".into()
        } else {
            caps.join(", ")
        }
    ));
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
        out.push(format!("  CPU         {}", n(cpu.load, " %")));
    }
    if let Some(ram) = stats.ram {
        out.push(format!(
            "  RAM         {} / {}",
            w(ram.used_mb, ""),
            w(ram.total_mb, " MB")
        ));
    }
    if let Some(d) = stats.disk {
        out.push(format!(
            "  Disk        {} / {}",
            n(d.used_gb, ""),
            n(d.total_gb, " GB")
        ));
    }
    if let Some(net) = stats.net {
        out.push(format!(
            "  Network     up {}, down {}",
            n(net.up_kbps, " kbit/s"),
            n(net.down_kbps, " kbit/s")
        ));
    }
    if let Some(g) = stats.gpu {
        out.push(format!(
            "  GPU         load {}, memory {} / {}, temperature {}",
            n(g.load, " %"),
            w(g.vram_used_mb, ""),
            w(g.vram_total_mb, " MB"),
            n(g.temp, " °C")
        ));
    }
    for (cap, what) in [
        ("stats.disk", "disk"),
        ("stats.net", "network"),
        ("stats.gpu", "GPU"),
    ] {
        if !caps.contains(&cap) {
            out.push(format!(
                "  {what:<11} not available on this computer (hidden on the board)"
            ));
        }
    }
    out
}

/// What is playing (read once; media is on), so a wrong player or an empty reading is visible
/// without the board.
fn media_now() -> Vec<String> {
    let Some(provider) = bureau_providers::system_media() else {
        return Vec::new();
    };
    // Through a poller with a limit: a wedged media service must not hang `bureau doctor`.
    let mut poller = bureau_core::poller::Poller::new("media", move || provider.now_playing());
    vec![match poller.poll(bureau_providers::media::MEDIA_TIMEOUT) {
        Ok(np) => media_line(&np),
        Err(e) => format!("Media       no answer ({})", printable(&e, 96)),
    }]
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
    use bureau_providers::integration::{Internet, Os, Outside};

    /// Each integration's report from a test config (no key saved, no OS provider), as doctor
    /// prints them.
    fn reports(text: &str) -> Vec<Report> {
        let cfg = bureau_core::config::parse(text).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let none = |_: &str| bureau_core::secrets::Token::new("");
        let outside = Outside {
            dir: dir.path(),
            secret: &none,
            internet: Internet::offline(),
            os: Os::none(),
        };
        bureau_runtime::assemble::reports(&cfg, &outside)
    }

    /// The whole of doctor's output in its order: what is not about an integration, the
    /// readings, then every integration in `hello`'s order with its lines, its warnings and what
    /// follows it.
    #[test]
    fn doctor_lays_out_the_sections_and_every_integrations_report_in_order() {
        let s = Sections {
            head: vec!["Bureau 0.3.0 (linux x86_64)".into()],
            secrets: vec!["  GitHub token   missing".into()],
            companion: "Companion   not running".into(),
            board: vec!["Board report none".into()],
            warnings: vec!["Warning     w".into()],
            readings: vec!["Readings    none on this OS yet".into()],
            reports: reports(
                "[[lights]]\nid = \"tv\"\nkind = \"govee\"\nip = \"192.168.2.40\"\n\
                 [[lights]]\nid = \"b\"\nkind = \"apple\"\nshortcut = \"Bed\"\n\
                 [github]\nrepos = [\"x\"]\n[[sites]]\nurl = \"https://example.com\"\n",
            ),
            after: vec![(CLAUDE, vec!["Claude      hooks installed: none".into()])],
        };
        assert_eq!(
            lines(&s),
            [
                "Bureau 0.3.0 (linux x86_64)",
                "Secrets",
                "  GitHub token   missing",
                "Companion   not running",
                "Board report none",
                "Warning     w",
                "Readings    none on this OS yet",
                "Media       not supported on this OS yet",
                "Lights      tv: Govee at 192.168.2.40",
                "Lights      b: not usable: Apple Home shortcuts aren't supported by this companion yet (macOS, M3)",
                "Claude      off ([claude] enabled = true in config.toml turns it on)",
                "Claude      hooks installed: none",
                "Transit     not configured ([transit_app] or [transit] in config.toml)",
                "GitHub      no GitHub token saved",
                "GitHub      warning: [github] repos: \"x\" is not owner/name; it is left out",
                "GitHub      warning: [github] is set but there is no token; save one on the Keys & tokens page of Bureau's settings, or set $BUREAU_GITHUB_TOKEN",
                "Countdowns  not configured ([countdowns] in config.toml)",
                "Uptime      1 website",
                "Internet    [internet] enabled = true turns it on",
                "Shortcuts   not supported on this OS yet",
                "Monitor     not supported on this OS yet",
            ]
        );
    }

    #[test]
    fn report_lines_cannot_move_the_cursor_or_forge_lines() {
        let r = Report::on("Lights", vec!["a\r\nSign-in     ready\x1b[2J".into()])
            .with_warnings(vec!["b\nc".into()]);
        assert_eq!(
            report_lines(&r),
            [
                "Lights      aSign-in     ready[2J",
                "Lights      warning: bc"
            ]
        );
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
