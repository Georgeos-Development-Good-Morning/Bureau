//! Everything the Bureau companion does that doesn't depend on the OS or the UI.

pub mod actions;
pub mod art;
pub mod atomic;
pub mod board_info;
pub mod boardhttp;
pub mod claude;
pub mod claude_tracker;
pub mod config;
pub mod config_view;
pub mod cover;
pub mod credentials;
pub mod diag;
pub mod feed;
pub mod lights;
pub mod link;
pub mod lock;
pub mod logging;
pub mod mdns;
pub mod ota;
pub mod pairing;
pub mod paths;
pub mod peek;
pub mod poller;
pub mod private;
pub mod protocol;
pub mod reconnect;
pub mod releases;
pub mod secrets;
pub mod selfupdate;
pub mod session;
pub mod settings;
pub mod shortcuts;
pub mod status;
pub mod telemetry;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod text;
pub mod throttle;
pub mod tls;
pub mod updates;

pub mod keyring;
#[cfg(windows)]
pub mod keyring_windows;

/// This OS's keychain with the `bureau` service, or None where M0 has none yet (macOS, Linux:
/// M2/M3; there only the environment variables work).
#[cfg(windows)]
pub fn system_keyring() -> Option<keyring::Keyring<keyring_windows::WinCredStore>> {
    Some(keyring::Keyring::new(
        keyring_windows::WinCredStore,
        secrets::KEYRING_SERVICE,
    ))
}
#[cfg(not(windows))]
pub fn system_keyring() -> Option<keyring::Keyring<keyring::MemoryStore>> {
    None
}
