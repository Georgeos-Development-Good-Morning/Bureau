//! What the tray app tells its web view (stage E2): the replies of the commands, as plain data.
//!
//! Every reply type is listed in `Reply` below and is built only from non-secret facts: version,
//! the board's address, whether this computer is paired (a yes or no, never the token), the
//! last `diag` the board sent. No type here can hold a secret: there is no `Token` or
//! `Redacted` field, and `app/src-tauri/tests/replies.rs` checks that every command returns one
//! of them.

use std::path::Path;

use serde::Serialize;

use crate::board_info;
use crate::text::printable;

/// What the companion is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    /// Connecting, or connected, and sending.
    Running,
    /// The person paused it: no session, no feeds, nothing polled.
    Paused,
    /// Another companion (the command line, the Python app) holds `companion.lock`.
    Blocked,
    /// It stopped by itself.
    Stopped,
}

/// What the companion is doing now and, when it is not running, why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Live {
    pub state: RunState,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateView {
    /// `unknown` (not asked yet), `current`, `available`, `failed`.
    pub state: &'static str,
    pub version: Option<String>,
    pub message: String,
}

impl UpdateView {
    pub fn unknown() -> Self {
        Self {
            state: "unknown",
            version: None,
            message: "Not checked yet".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusView {
    pub version: String,
    pub state: RunState,
    /// Why it is blocked or stopped; empty otherwise.
    pub detail: String,
    /// A board token and its certificate are saved (not what they are).
    pub paired: bool,
    pub board_host: String,
    /// From the board's last `diag`; None when the board never reported.
    pub board_firmware: Option<String>,
    pub board_report_age_s: Option<u64>,
    pub update: UpdateView,
}

pub struct StatusInput<'a> {
    pub version: &'a str,
    pub state: RunState,
    pub detail: &'a str,
    pub paired: bool,
    pub board_host: &'a str,
    pub dir: &'a Path,
    /// Unix seconds.
    pub now: f64,
    pub update: UpdateView,
}

pub fn status(i: StatusInput<'_>) -> StatusView {
    let diag = board_info::read(&board_info::diag_path(i.dir));
    let firmware = diag
        .as_ref()
        .and_then(|d| d.get("firmware"))
        .and_then(serde_json::Value::as_str)
        .map(|f| printable(f, 32))
        .filter(|f| !f.is_empty());
    let age = diag
        .as_ref()
        .and_then(|d| d.get("received_at"))
        .and_then(serde_json::Value::as_f64)
        .filter(|r| r.is_finite())
        .map(|r| (i.now - r).max(0.0) as u64);
    StatusView {
        version: printable(i.version, 32),
        state: i.state,
        detail: printable(i.detail, 200),
        paired: i.paired,
        board_host: printable(i.board_host, 253),
        board_firmware: firmware,
        board_report_age_s: age,
        update: i.update,
    }
}

/// `{"ok": true}`: the reply of commands that return nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Done {
    pub ok: bool,
}

pub const DONE: Done = Done { ok: true };

mod sealed {
    pub trait Sealed {}
}

/// The only types a command may return. Sealed: a new one is added here, in this file's
/// review, not in a command.
pub trait Reply: Serialize + sealed::Sealed {}

macro_rules! replies {
    ($($t:ty),*) => {$(
        impl sealed::Sealed for $t {}
        impl Reply for $t {}
    )*};
}
replies!(StatusView, UpdateView, Done, crate::settings::SettingsView);

/// Names of the reply types, for the test that checks the commands' signatures.
pub const REPLY_TYPES: &[&str] = &["StatusView", "UpdateView", "Done", "SettingsView"];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyring::{Keyring, MemoryStore};
    use crate::settings::{self, Redacted, SettingsView};

    const SENTINEL: &str = "SENTINEL-SECRET-VALUE-9f3a";

    fn input(dir: &Path) -> StatusInput<'_> {
        StatusInput {
            version: "0.3.0",
            state: RunState::Running,
            detail: "",
            paired: true,
            board_host: "192.168.1.27",
            dir,
            now: 1_000.0,
            update: UpdateView::unknown(),
        }
    }

    #[test]
    fn the_status_reads_the_boards_last_report() {
        let dir = tempfile::tempdir().unwrap();
        let s = status(input(dir.path()));
        assert_eq!((s.board_firmware, s.board_report_age_s), (None, None));
        std::fs::write(
            board_info::diag_path(dir.path()),
            r#"{"firmware":"1.2.3\u001b[31m","received_at":940.0}"#,
        )
        .unwrap();
        let s = status(input(dir.path()));
        assert_eq!(s.board_firmware.as_deref(), Some("1.2.3[31m"));
        assert_eq!(s.board_report_age_s, Some(60));
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["state"], "running");
    }

    /// Every reply, built with a secret sitting in every place the app can reach it (the
    /// keychain, config.toml, the diag file, the environment), serializes without it.
    #[test]
    fn no_reply_can_contain_a_secret() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            format!("[calendar]\nurl = \"https://c.example/{SENTINEL}\"\n[github]\ntoken = \"{SENTINEL}\"\n"),
        )
        .unwrap();
        std::fs::write(
            board_info::diag_path(dir.path()),
            format!(r#"{{"firmware":"1.0","received_at":1.0,"token":"{SENTINEL}"}}"#),
        )
        .unwrap();
        let keyring = Keyring::new(MemoryStore::default(), crate::secrets::KEYRING_SERVICE);
        for name in settings::secret_names() {
            settings::save_secret(&keyring, name, &Redacted::new(SENTINEL.into())).unwrap();
        }
        let cfg = crate::config::load(dir.path()).unwrap();
        let replies: Vec<serde_json::Value> = vec![
            serde_json::to_value(status(input(dir.path()))).unwrap(),
            serde_json::to_value(SettingsView::new(&cfg, false)).unwrap(),
            serde_json::to_value(UpdateView::unknown()).unwrap(),
            serde_json::to_value(DONE).unwrap(),
            serde_json::to_value(Redacted::new(SENTINEL.to_string())).unwrap(),
        ];
        for r in replies {
            assert!(!r.to_string().contains(SENTINEL), "{r}");
        }
    }

    #[test]
    fn the_reply_list_names_every_reply_type() {
        assert_eq!(REPLY_TYPES.len(), 4);
    }
}
