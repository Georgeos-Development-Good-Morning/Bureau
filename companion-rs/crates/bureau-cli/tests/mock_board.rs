//! `bureau run` against the Python mock board over wss, as separate processes.
//! Needs uv: run with `cargo test -p bureau-cli -- --include-ignored`. BUREAU_MOCK_BOARD overrides
//! the command (default: `uv run --project <repo>/companion bureau-mock-board`).

mod common;

use std::process::Command;
use std::time::Duration;

use common::{Kill, start_mock};

#[test]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
fn run_signs_in_and_sends_valid_stats_over_wss() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let mut mock = start_mock(tmp.path(), false, &["--token", "dev"]);
    let (port, tls_dir) = (mock.port, mock.tls_dir.clone());

    std::fs::copy(tls_dir.join("board.crt"), config_dir.join("board-cert.pem")).unwrap();
    std::fs::write(
        config_dir.join("config.toml"),
        format!("[board]\nhost = \"127.0.0.1\"\ntls_port = {port}\n"),
    )
    .unwrap();

    let companion = Command::new(env!("CARGO_BIN_EXE_bureau"))
        .arg("run")
        .env("BUREAU_CONFIG_DIR", &config_dir)
        .env("BUREAU_TOKEN", "dev")
        .env("RUST_LOG", "info")
        .spawn()
        .unwrap();
    let companion = Kill {
        child: companion,
        group: false,
    };
    mock.drain(Duration::from_secs(5));
    drop(companion);

    let lines = &mock.lines;
    let all = lines.join("\n");
    assert!(
        all.contains(&format!("hello from bureau {}", env!("CARGO_PKG_VERSION"))),
        "no hello:\n{all}"
    );
    let stats = lines.iter().filter(|l| l.contains("stats ")).count();
    assert!(
        stats >= 3,
        "expected a stats message every second, got {stats}:\n{all}"
    );
    assert!(
        !all.contains("PROTOCOL VIOLATION"),
        "the mock board found a problem:\n{all}"
    );
}

#[test]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
fn run_sends_a_lights_message_the_mock_board_accepts() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let mut mock = start_mock(tmp.path(), false, &["--token", "dev"]);
    let (port, tls_dir) = (mock.port, mock.tls_dir.clone());

    std::fs::copy(tls_dir.join("board.crt"), config_dir.join("board-cert.pem")).unwrap();
    // Lights by address only, on loopback: nothing is scanned for, and what the companion sends
    // to a light goes to this computer's own port 4003, where nobody listens.
    std::fs::write(
        config_dir.join("config.toml"),
        format!(
            "[board]\nhost = \"127.0.0.1\"\ntls_port = {port}\n\n\
             [[lights]]\nid = \"desk\"\nname = \"Desk lamp\"\nkind = \"govee\"\nip = \"127.0.0.1\"\n\n\
             [[lights]]\nid = \"attic\"\nname = \"Attic\"\nkind = \"govee\"\nip = \"127.0.0.1\"\n\n\
             [[lights]]\nid = \"lamp1\"\nkind = \"govee\"\nip = \"127.0.0.1\"\n\n\
             [[lights]]\nid = \"lamp2\"\nkind = \"govee\"\nip = \"127.0.0.1\"\n\n\
             [[light_groups]]\nid = \"living\"\nname = \"Living room\"\nmembers = [\"lamp1\", \"lamp2\"]\n\n\
             [light_board]\nhidden = [\"attic\"]\n"
        ),
    )
    .unwrap();

    let companion = Command::new(env!("CARGO_BIN_EXE_bureau"))
        .arg("run")
        .env("BUREAU_CONFIG_DIR", &config_dir)
        .env("BUREAU_TOKEN", "dev")
        .env("RUST_LOG", "info")
        .spawn()
        .unwrap();
    let companion = Kill {
        child: companion,
        group: false,
    };
    mock.drain(Duration::from_secs(5));
    drop(companion);

    let all = mock.lines.join("\n");
    assert!(
        all.contains("lights"),
        "no lights message or capability:\n{all}"
    );
    let lights: Vec<_> = mock
        .lines
        .iter()
        .filter(|l| l.contains("lights ") && l.contains("Desk lamp"))
        .collect();
    assert!(
        !lights.is_empty(),
        "the mock board saw no `lights` message:\n{all}"
    );
    // A group and a hidden entry: the mock board's group and `all` checks see real output.
    assert!(
        mock.lines
            .iter()
            .any(|l| l.contains("lights ") && l.contains("Living room") && l.contains("Attic")),
        "no `lights` message with the group and `all`:\n{all}"
    );
    assert!(
        !all.contains("PROTOCOL VIOLATION"),
        "the mock board found a problem:\n{all}"
    );
}

#[test]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
fn a_claude_hook_run_reaches_the_mock_board_as_a_valid_claude_message() {
    use std::io::Write;
    use std::process::Stdio;

    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let mut mock = start_mock(tmp.path(), false, &["--token", "dev"]);
    let (port, tls_dir) = (mock.port, mock.tls_dir.clone());

    std::fs::copy(tls_dir.join("board.crt"), config_dir.join("board-cert.pem")).unwrap();
    std::fs::write(
        config_dir.join("config.toml"),
        format!("[board]\nhost = \"127.0.0.1\"\ntls_port = {port}\n\n[claude]\nenabled = true\n"),
    )
    .unwrap();

    let companion = Command::new(env!("CARGO_BIN_EXE_bureau"))
        .arg("run")
        .env("BUREAU_CONFIG_DIR", &config_dir)
        .env("BUREAU_TOKEN", "dev")
        .env("RUST_LOG", "info")
        .spawn()
        .unwrap();
    let companion = Kill {
        child: companion,
        group: false,
    };
    // The companion makes the spool folder when it starts; the hooks write once it is there.
    let spool = config_dir.join("claude-spool");
    for _ in 0..100 {
        if spool.is_dir() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(spool.is_dir(), "the companion never made its spool folder");
    for event in [
        r#"{"session_id":"3f2a91c0-aaaa","hook_event_name":"UserPromptSubmit","cwd":"/home/u/bureau","prompt":"SECRET-PROMPT"}"#,
        r#"{"session_id":"3f2a91c0-aaaa","hook_event_name":"PermissionRequest","cwd":"/home/u/bureau","tool_name":"Bash","tool_input":{"command":"SECRET-ARG"}}"#,
    ] {
        // The very binary Claude Code runs (`bureau claude-hook`): silent, exit 0.
        let mut hook = Command::new(env!("CARGO_BIN_EXE_bureau"))
            .arg("claude-hook")
            .env("BUREAU_CONFIG_DIR", &config_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        hook.stdin
            .take()
            .unwrap()
            .write_all(event.as_bytes())
            .unwrap();
        let out = hook.wait_with_output().unwrap();
        assert!(out.status.success() && out.stdout.is_empty() && out.stderr.is_empty());
        std::thread::sleep(Duration::from_millis(20));
    }
    mock.drain(Duration::from_secs(5));
    drop(companion);

    let all = mock.lines.join("\n");
    assert!(
        mock.lines
            .iter()
            .any(|l| l.contains("bureau") && l.contains("permission (Bash)")),
        "the mock board saw no permission session:\n{all}"
    );
    assert!(
        !all.contains("SECRET"),
        "text from the hook payload leaked:\n{all}"
    );
    assert!(
        !all.contains("PROTOCOL VIOLATION"),
        "the mock board found a problem:\n{all}"
    );
}
