//! The replies the settings window gets, as snapshots (`tests/snapshots/`): any change to what
//! the window can see shows up in review. Unknown values are `null` (the page shows a dash),
//! never 0, and no secret appears in any of them.

use bureau_core::config;
use bureau_core::config_view::ConfigView;
use bureau_core::settings::SettingsView;
use bureau_core::standing::{Severity, Standing};
use bureau_core::status::{RunState, StatusInput, UpdateView, UsageView, status};
use bureau_core::telemetry::{FeedSnapshot, LightRecord, Snapshot};

const SENTINEL: &str = "SENTINEL-SNAPSHOT-5e2c";

fn input<'a>(dir: &'a std::path::Path, state: RunState, live: Snapshot) -> StatusInput<'a> {
    StatusInput {
        version: "0.3.0",
        state,
        detail: "",
        standing: match state {
            RunState::Running if live.connected_for_s.is_some() => {
                Standing::new("Connected", Severity::Good, "Connected to your board.")
            }
            _ => Standing::of_gate(state, ""),
        },
        paired: true,
        board_host: "bureau.local",
        dir,
        now: 1_000.0,
        update: UpdateView::unknown(),
        live,
        usage: UsageView::default(),
    }
}

#[test]
fn status_while_connected() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("board-diag.json"),
        r#"{"firmware":"0.2.8029","received_at":990.0,"rssi":-49}"#,
    )
    .unwrap();
    let live = Snapshot {
        connected_for_s: Some(8_040),
        firmware: Some("0.2.8029".into()),
        feeds: vec![
            FeedSnapshot {
                name: "media".into(),
                label: "Music".into(),
                last_ok_age_s: Some(0),
                error: None,
                detail: Some("Playing".into()),
            },
            FeedSnapshot {
                name: "github".into(),
                label: "GitHub".into(),
                last_ok_age_s: None,
                error: Some("rate limited (next try in 60 s)".into()),
                detail: None,
            },
            FeedSnapshot {
                name: "lights".into(),
                label: "Lights".into(),
                last_ok_age_s: Some(12),
                error: None,
                detail: Some("1 found, 1 unreachable".into()),
            },
        ],
        lights: vec![
            LightRecord {
                id: "desk".into(),
                name: "Desk lamp".into(),
                state: "found",
            },
            LightRecord {
                id: "tv".into(),
                name: "TV".into(),
                state: "unreachable",
            },
        ],
    };
    let mut i = input(dir.path(), RunState::Running, live);
    i.usage = UsageView {
        cpu_percent: Some(0.34),
        memory_bytes: Some(9_437_184),
    };
    insta::assert_json_snapshot!(status(i));
}

#[test]
fn status_with_everything_unknown() {
    let dir = tempfile::tempdir().unwrap();
    insta::assert_json_snapshot!(status(input(
        dir.path(),
        RunState::Running,
        Snapshot::default()
    )));
}

#[test]
fn status_while_paused_hides_live_data() {
    let dir = tempfile::tempdir().unwrap();
    let live = Snapshot {
        connected_for_s: Some(5),
        ..Snapshot::default()
    };
    insta::assert_json_snapshot!(status(input(dir.path(), RunState::Paused, live)));
}

const FILE: &str = r#"
[board]
host = "192.168.1.27"
tls_port = 8443
[claude]
enabled = true
[github]
token = "SENTINEL-SNAPSHOT-5e2c"
repos = ["octo/cat"]
[[shortcuts]]
id = "lock"
label = "Lock"
kind = "lock"
target = "https://x.example/?key=SENTINEL-SNAPSHOT-5e2c"
[[lights]]
id = "desk"
name = "Desk lamp"
kind = "govee"
ip = "10.0.0.41"
[[sites]]
name = "Blog"
url = "https://blog.example/a?token=SENTINEL-SNAPSHOT-5e2c"
"#;

#[test]
fn settings_view() {
    let cfg = config::parse(FILE).unwrap();
    let json = serde_json::to_string(&SettingsView::new(&cfg, true)).unwrap();
    assert!(!json.contains(SENTINEL));
    insta::assert_json_snapshot!(SettingsView::new(&cfg, true));
    insta::assert_json_snapshot!(
        "settings_view_defaults",
        SettingsView::new(&config::parse("").unwrap(), false)
    );
}

#[test]
fn config_view_with_github_saved_and_the_rest_not_set() {
    let cfg = config::parse(FILE).unwrap();
    let view = ConfigView::new(&cfg, &|name| name == "github");
    assert!(!serde_json::to_string(&view).unwrap().contains(SENTINEL));
    insta::assert_json_snapshot!(view);
}

#[test]
fn config_view_of_an_empty_file() {
    insta::assert_json_snapshot!(ConfigView::new(&config::parse("").unwrap(), &|_| false));
}
