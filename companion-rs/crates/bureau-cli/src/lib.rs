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

/// The GitHub token ($BUREAU_GITHUB_TOKEN, else the keychain's `github-token`): the releases of
/// the private repository need it, so every release check reads it, whether or not config.toml
/// has `[github]` (only the GitHub tab needs that section). Never printed.
pub fn github_token() -> String {
    bureau_core::secrets::system()
        .value(&bureau_core::secrets::GITHUB)
        .expose()
        .to_string()
}
