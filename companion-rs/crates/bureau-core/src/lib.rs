//! Everything the Bureau companion does that doesn't depend on the OS or the UI.

pub mod actions;
pub mod art;
pub mod atomic;
pub mod board_info;
pub mod board_slots;
pub mod boardhttp;
pub mod claude;
pub mod claude_tracker;
pub mod command;
pub mod companion_update;
pub mod config;
pub mod config_view;
pub mod cover;
pub mod credentials;
pub mod diag;
pub mod feed;
pub mod firmware_signature;
pub mod installed;
pub mod light_layout;
pub mod lights;
pub mod link;
pub mod lock;
pub mod logging;
pub mod mdns;
pub mod ota;
pub mod pairing;
pub mod paths;
pub mod peek;
pub mod per_key;
pub mod poller;
pub mod private;
pub mod protocol;
pub mod reconnect;
#[cfg(feature = "release-signing")]
pub mod release_signing;
pub mod releases;
pub mod secrets;
pub mod selfupdate;
pub mod session;
pub mod settings;
pub mod shortcuts;
pub mod standing;
pub mod status;
pub mod telemetry;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod text;
pub mod throttle;
pub mod tls;
pub mod update_fate;
pub mod update_state;
pub mod updates;
pub mod web;

pub mod keyring;
#[cfg(windows)]
pub mod keyring_windows;

/// The keychain service name: "bureau", unless `BUREAU_KEYRING_SERVICE` names another plain
/// name (letters, digits, `-`, `_`, at most 64). A test run uses its own, so it can neither read
/// nor write the person's real entries (as `BUREAU_CONFIG_DIR` does for the folder). Unset or
/// empty means "bureau"; set to anything else that is not a plain name is an error, never a
/// fall back to the real service: a test that mistyped the name must not touch real entries.
pub fn keyring_service() -> Result<String, String> {
    keyring_service_from(std::env::var_os("BUREAU_KEYRING_SERVICE"))
}

fn keyring_service_from(value: Option<std::ffi::OsString>) -> Result<String, String> {
    let Some(value) = value.filter(|v| !v.is_empty()) else {
        return Ok(secrets::KEYRING_SERVICE.to_string());
    };
    match value.to_str() {
        Some(n)
            if n.len() <= 64
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') =>
        {
            Ok(n.to_string())
        }
        _ => Err("BUREAU_KEYRING_SERVICE is set but is not a plain name (letters, digits, - and _, at most 64 characters)".into()),
    }
}

/// This OS's keychain with the `bureau` service, or None where M0 has none yet (macOS, Linux:
/// M2/M3; there only the environment variables work).
#[cfg(windows)]
pub fn system_keyring() -> Option<keyring::Keyring<keyring_windows::WinCredStore>> {
    match keyring_service() {
        Ok(service) => {
            if service != secrets::KEYRING_SERVICE {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| {
                    tracing::warn!(
                        "using the keychain service {service:?} (BUREAU_KEYRING_SERVICE), not the real one"
                    );
                });
            }
            Some(keyring::Keyring::new(
                keyring_windows::WinCredStore,
                &service,
            ))
        }
        Err(why) => {
            // Never the real service: no keychain at all until the variable is fixed.
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::error!("{why}; no keychain is used"));
            None
        }
    }
}
#[cfg(not(windows))]
pub fn system_keyring() -> Option<keyring::Keyring<keyring::MemoryStore>> {
    None
}

#[cfg(test)]
mod service_tests {
    use super::keyring_service_from as f;
    use std::ffi::OsString;

    fn os(s: &str) -> Option<OsString> {
        Some(OsString::from(s))
    }

    #[test]
    fn the_keychain_service_is_bureau_when_unset_or_empty_and_a_plain_name_otherwise() {
        assert_eq!(f(None), Ok("bureau".into()));
        assert_eq!(f(os("")), Ok("bureau".into()));
        assert_eq!(f(os("bureau-e3-test")), Ok("bureau-e3-test".into()));
        assert_eq!(f(os("bureau")), Ok("bureau".into()));
    }

    #[test]
    fn a_set_but_invalid_name_is_an_error_never_the_real_service() {
        for bad in ["a b", "x/y", r"a\b", " ", "é", &"a".repeat(65)] {
            assert!(f(os(bad)).is_err(), "{bad}");
        }
    }
}
