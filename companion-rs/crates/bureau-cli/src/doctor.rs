//! `bureau doctor`: what this computer has, without printing any secret.

use std::path::Path;

use bureau_core::config::Config;
use bureau_core::lock::{InstanceLock, LOCK_NAME};
use bureau_core::secrets::SECRETS;
use bureau_core::tls::{fingerprint, load_cert};
use bureau_providers::system_stats;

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
    let mut stats = system_stats();
    let caps = stats.capabilities();
    println!(
        "Readings    {}",
        if caps.is_empty() {
            "none on this OS yet".into()
        } else {
            caps.join(", ")
        }
    );
    let _ = stats.read();
    std::thread::sleep(std::time::Duration::from_millis(250));
    let s = stats.read();
    if let Some(cpu) = s.cpu {
        println!(
            "  CPU         {}",
            cpu.load.map_or_else(|| "—".into(), |l| format!("{l:.1} %"))
        );
    }
    if let Some(ram) = s.ram {
        println!("  RAM         {} / {} MB", ram.used_mb, ram.total_mb);
    }
    std::process::ExitCode::SUCCESS
}
