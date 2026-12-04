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

/// The keychain service name: "bureau", unless `BUREAU_KEYRING_SERVICE` names another plain
/// name. A test run uses its own, so it can neither read nor write the person's real entries
/// (as `BUREAU_CONFIG_DIR` does for the folder).
pub fn keyring_service() -> String {
    keyring_service_from(std::env::var("BUREAU_KEYRING_SERVICE").ok())
}

fn keyring_service_from(name: Option<String>) -> String {
    name.filter(|n| {
        !n.is_empty()
            && n.len() <= 64
            && n.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
    .unwrap_or_else(|| secrets::KEYRING_SERVICE.to_string())
}

/// This OS's keychain with the `bureau` service, or None where M0 has none yet (macOS, Linux:
/// M2/M3; there only the environment variables work).
#[cfg(windows)]
pub fn system_keyring() -> Option<keyring::Keyring<keyring_windows::WinCredStore>> {
    Some(keyring::Keyring::new(
        keyring_windows::WinCredStore,
        &keyring_service(),
    ))
}
#[cfg(not(windows))]
pub fn system_keyring() -> Option<keyring::Keyring<keyring::MemoryStore>> {
    None
}

#[cfg(test)]
mod service_tests {
    use super::keyring_service_from as f;

    #[test]
    fn the_keychain_service_is_bureau_unless_a_plain_name_is_given() {
        assert_eq!(f(None), "bureau");
        assert_eq!(f(Some("bureau-e3-test".into())), "bureau-e3-test");
        for bad in ["", "a b", "x/y", r"a\b", &"a".repeat(65)] {
            assert_eq!(f(Some(bad.into())), "bureau", "{bad}");
        }
    }
}
