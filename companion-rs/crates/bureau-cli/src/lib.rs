//! The `bureau` command line's commands as a library (main.rs is the shell). Running the
//! companion itself is the Runtime's (`bureau_runtime`), shared with the tray app.

pub mod claude_hook;
pub mod claude_setup;
pub mod console;
pub mod debug;
pub mod doctor;
pub mod doctor_warnings;
pub mod firmware;
pub mod govee_setup;
pub mod init;
pub mod installer;
#[cfg(windows)]
pub mod installer_windows;
pub mod omp_setup;
pub mod pair;
pub mod self_update;
pub mod transit_find;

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

pub use bureau_runtime::{computer_name, github_token, os_name};
