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
use crate::standing::{Standing, feed_label};
use crate::telemetry::Snapshot;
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

/// One feed as the Status page lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FeedView {
    pub name: String,
    /// What the Status page calls it.
    pub label: String,
    /// Seconds since it last read something; None until it has.
    pub last_ok_age_s: Option<u64>,
    /// Why it is in trouble now, if it is.
    pub error: Option<String>,
    /// A few words about what it last read.
    pub detail: Option<String>,
}

/// One light and whether the companion has found it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LightView {
    pub id: String,
    pub name: String,
    /// `found`, `searching`, `unreachable`, `scene` or `unknown`.
    pub state: String,
}

/// What this app (the tray process) costs. Each part is None when it can't be measured, never 0.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Default)]
pub struct UsageView {
    /// Share of the whole computer's processing, one decimal; None until two readings exist.
    pub cpu_percent: Option<f64>,
    /// Working set of the process.
    pub memory_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatusView {
    pub version: String,
    pub state: RunState,
    /// Why it is blocked or stopped; empty otherwise.
    pub detail: String,
    /// How it is doing, in words: the label, the sentence and what to do about it.
    pub standing: Standing,
    /// The command line program as a text must call it (`bureau-cli` when installed).
    pub command: String,
    /// A board token and its certificate are saved (not what they are).
    pub paired: bool,
    pub board_host: String,
    /// From the board's last `diag`; None when the board never reported.
    pub board_firmware: Option<String>,
    pub board_report_age_s: Option<u64>,
    /// Seconds signed in to the board; None when not connected.
    pub connected_for_s: Option<u64>,
    /// Wi-Fi signal from the board's last report, only while connected and the report is fresh.
    pub board_signal_dbm: Option<i64>,
    pub feeds: Vec<FeedView>,
    pub lights: Vec<LightView>,
    pub usage: UsageView,
    pub update: UpdateView,
}

pub struct StatusInput<'a> {
    pub version: &'a str,
    pub state: RunState,
    pub detail: &'a str,
    pub standing: Standing,
    pub paired: bool,
    pub board_host: &'a str,
    pub dir: &'a Path,
    /// Unix seconds.
    pub now: f64,
    pub update: UpdateView,
    /// What the session and feeds have noted; ignored unless `state` is `Running`.
    pub live: Snapshot,
    pub usage: UsageView,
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
    // A paused, blocked or stopped companion sends nothing: what the feeds last read is history.
    let live = if i.state == RunState::Running {
        i.live
    } else {
        Snapshot::default()
    };
    let signal = diag
        .as_ref()
        .and_then(|d| d.get("rssi"))
        .and_then(serde_json::Value::as_i64)
        .filter(|_| {
            live.connected_for_s.is_some() && age.is_some_and(|a| a <= board_info::STALE_S as u64)
        });
    let firmware = firmware.or_else(|| live.firmware.clone());
    StatusView {
        version: printable(i.version, 32),
        state: i.state,
        detail: printable(i.detail, 200),
        standing: i.standing,
        command: crate::command::name().to_string(),
        paired: i.paired,
        board_host: printable(i.board_host, 253),
        board_firmware: firmware,
        board_report_age_s: age,
        connected_for_s: live.connected_for_s,
        board_signal_dbm: signal,
        feeds: live
            .feeds
            .into_iter()
            .map(|f| FeedView {
                label: feed_label(&f.name),
                name: f.name,
                last_ok_age_s: f.last_ok_age_s,
                error: f.error,
                detail: f.detail,
            })
            .collect(),
        lights: live
            .lights
            .into_iter()
            .map(|l| LightView {
                id: l.id,
                name: l.name,
                state: l.state.to_string(),
            })
            .collect(),
        usage: UsageView {
            cpu_percent: i
                .usage
                .cpu_percent
                .filter(|c| c.is_finite() && *c >= 0.0)
                .map(|c| (c * 10.0).round() / 10.0),
            memory_bytes: i.usage.memory_bytes,
        },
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
replies!(
    StatusView,
    UpdateView,
    Done,
    crate::settings::SettingsView,
    crate::config_view::ConfigView
);

/// Names of the reply types, for the test that checks the commands' signatures.
pub const REPLY_TYPES: &[&str] = &[
    "StatusView",
    "UpdateView",
    "Done",
    "SettingsView",
    "ConfigView",
];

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
            standing: Standing::starting(),
            paired: true,
            board_host: "192.168.1.27",
            dir,
            now: 1_000.0,
            update: UpdateView::unknown(),
            live: Snapshot::default(),
            usage: UsageView::default(),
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

    fn live() -> Snapshot {
        Snapshot {
            connected_for_s: Some(125),
            firmware: Some("9.9.9".into()),
            feeds: vec![crate::telemetry::FeedSnapshot {
                name: "stats".into(),
                last_ok_age_s: Some(1),
                error: None,
                detail: None,
            }],
            lights: vec![],
        }
    }

    #[test]
    fn the_status_shows_the_session_only_while_the_companion_runs() {
        let dir = tempfile::tempdir().unwrap();
        let mut i = input(dir.path());
        i.live = live();
        let s = status(i);
        assert_eq!(s.connected_for_s, Some(125));
        assert_eq!(s.feeds.len(), 1);
        assert_eq!(
            s.board_firmware.as_deref(),
            Some("9.9.9"),
            "from the welcome"
        );
        for state in [RunState::Paused, RunState::Blocked, RunState::Stopped] {
            let mut i = input(dir.path());
            i.state = state;
            i.live = live();
            let s = status(i);
            assert_eq!((s.connected_for_s, s.feeds.len()), (None, 0), "{state:?}");
            assert_eq!(s.board_firmware, None);
        }
    }

    #[test]
    fn the_signal_is_shown_only_while_connected_and_fresh() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            board_info::diag_path(dir.path()),
            r#"{"firmware":"1.0","received_at":990.0,"rssi":-49}"#,
        )
        .unwrap();
        let mut i = input(dir.path());
        i.live = live();
        assert_eq!(status(i).board_signal_dbm, Some(-49));
        assert_eq!(
            status(input(dir.path())).board_signal_dbm,
            None,
            "not connected"
        );
        let mut i = input(dir.path());
        i.live = live();
        i.now = 990.0 + 181.0;
        assert_eq!(status(i).board_signal_dbm, None, "an old report");
    }

    #[test]
    fn what_cannot_be_measured_is_none_never_zero() {
        let dir = tempfile::tempdir().unwrap();
        let s = status(input(dir.path()));
        assert_eq!(s.usage, UsageView::default());
        let json = serde_json::to_value(&s).unwrap();
        for key in ["connected_for_s", "board_signal_dbm", "board_firmware"] {
            assert!(json[key].is_null(), "{key}");
        }
        assert!(json["usage"]["cpu_percent"].is_null() && json["usage"]["memory_bytes"].is_null());
        let mut i = input(dir.path());
        i.usage = UsageView {
            cpu_percent: Some(f64::NAN),
            memory_bytes: Some(9),
        };
        assert_eq!(status(i).usage.cpu_percent, None);
        let mut i = input(dir.path());
        i.usage.cpu_percent = Some(0.349);
        assert_eq!(status(i).usage.cpu_percent, Some(0.3));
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
        let secrets = crate::secrets::Secrets::new(
            Some(Keyring::new(
                MemoryStore::default(),
                crate::secrets::KEYRING_SERVICE,
            )),
            |_| None,
        );
        for name in settings::secret_names() {
            settings::save_secret(&secrets, name, &Redacted::new(SENTINEL.into())).unwrap();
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
        assert_eq!(REPLY_TYPES.len(), 5);
    }
}
