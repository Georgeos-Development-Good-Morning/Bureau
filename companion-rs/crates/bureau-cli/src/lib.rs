//! The companion's programs as a library: the `bureau` command line (main.rs) and the tray app
//! (companion-rs/app) are both thin shells over what is here.

pub mod assemble;
pub mod calendar_http;
pub mod claude_hook;
pub mod claude_setup;
pub mod console;
pub mod debug;
pub mod doctor;
pub mod doctor_warnings;
pub mod firmware;
pub mod github_http;
pub mod govee_setup;
pub mod init;
pub mod installer;
#[cfg(windows)]
pub mod installer_windows;
pub mod omp_setup;
pub mod pair;
pub mod run;
#[cfg(test)]
mod secrets_audit;
pub mod self_update;
pub mod transit_find;
pub mod uptime_http;
pub mod web_http;

use bureau_core::secrets::secret_value;

/// `20261205-143000`: the local time at `now` (UNIX seconds), for file names.
pub fn local_stamp(now: f64) -> String {
    let wall =
        bureau_providers::localtime::Wall::at(now, &bureau_providers::localtime::system_zone());
    let secs = (wall.secs.floor() as i64).rem_euclid(60);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        wall.year,
        wall.month,
        wall.day,
        wall.minute_of_day / 60,
        wall.minute_of_day % 60,
        secs
    )
}

pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "computer".into())
        .split('.')
        .next()
        .unwrap_or("computer")
        .to_string()
}

pub fn os_name() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

/// $BUREAU_GITHUB_TOKEN, else the keychain's `github-token`: lets the releases of a private
/// repository be read. Never printed.
pub fn github_token() -> String {
    secret("github")
}

/// The value of a secret named in `bureau_core::secrets::SECRETS` ("transit", "stm", "github"):
/// its environment variable, else the keychain; empty when neither has it. Never printed.
pub fn secret(name: &str) -> String {
    let Some(secret) = bureau_core::secrets::by_name(name) else {
        return String::new();
    };
    let stored =
        bureau_core::system_keyring().and_then(|k| k.get(secret.keyring_user).ok().flatten());
    secret_value(bureau_core::secrets::env_secret(secret.env), stored)
}
