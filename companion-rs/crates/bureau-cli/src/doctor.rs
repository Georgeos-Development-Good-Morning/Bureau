//! `bureau doctor`: what this computer has, without printing any secret.

use std::path::Path;

use bureau_core::config::Config;
use bureau_core::lock::{InstanceLock, LOCK_NAME};
use bureau_core::secrets::SECRETS;
use bureau_core::tls::{fingerprint, load_cert};
use bureau_providers::{Stats, system_sources};

pub fn doctor(dir: &Path, cfg: &Config) -> std::process::ExitCode {
    println!(
        "Bureau {} ({} {})",
        env!("CARGO_PKG_VERSION"),
        crate::os_name(),
        std::env::consts::ARCH
    );
    println!("Config      {}", dir.display());
    println!(
        "Board       {} (encrypted port {})",
        cfg.board.host, cfg.board.tls_port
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
                let state = if std::env::var(s.env).is_ok_and(|v| !v.is_empty()) {
                    format!("from ${}", s.env)
                } else {
                    // Only the target name is shown, never the value.
                    match k.find(s.keyring_user) {
                        Ok(Some((_, target))) => format!("found (Credential Manager: {target})"),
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
    readings();
    std::process::ExitCode::SUCCESS
}

/// What this computer reports, with one sample of each value. Two reads a second apart, as the
/// rates (CPU, network, GPU) need a first sample to compare with.
fn readings() {
    let mut sources = system_sources();
    let caps: Vec<_> = sources.iter().flat_map(|s| s.capabilities()).collect();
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
            match source.read() {
                Ok(s) => stats.merge(&s),
                Err(e) if round == 1 => println!("  {:<12} unavailable: {e}", source.name()),
                Err(_) => {}
            }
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
