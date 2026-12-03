//! `bureau run` against the Python mock board over wss, as separate processes.
//! Needs uv: run with `cargo test -p bureau-cli -- --include-ignored`. BUREAU_MOCK_BOARD overrides
//! the command (default: `uv run --project <repo>/companion bureau-mock-board`).

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Kills the child on drop. On Unix the mock board (`group`) runs in its own process group and
/// the whole group goes: `uv run` starts python as a child, and one left behind would hold the
/// test's pipes open forever. The companion is killed by its pid alone, never as a group.
struct Kill {
    child: Child,
    #[cfg_attr(not(unix), allow(dead_code))]
    group: bool,
}
impl Drop for Kill {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.group {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{}", self.child.id())])
                .status();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
fn run_signs_in_and_sends_valid_stats_over_wss() {
    let tmp = tempfile::tempdir().unwrap();
    let tls_dir = tmp.path().join("tls");
    let config_dir = tmp.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let port = free_port();

    let mock_cmd = std::env::var("BUREAU_MOCK_BOARD").unwrap_or_else(|_| {
        format!(
            "uv run --project {} bureau-mock-board",
            repo().join("companion").display()
        )
    });
    let mut parts = mock_cmd.split_whitespace();
    let mut mock = Command::new(parts.next().unwrap());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut mock, 0);
    mock.args(parts)
        .args(["--tls", "--tls-dir"])
        .arg(&tls_dir)
        .args(["--port", &port.to_string(), "--token", "dev"])
        .env("PYTHONUNBUFFERED", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut mock = Kill {
        child: mock.spawn().expect("start the mock board"),
        group: true,
    };

    let (tx, rx) = mpsc::channel::<String>();
    let stdout = mock.child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let mut lines = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(60); // the first `uv run` may sync
    while !lines
        .iter()
        .any(|l: &String| l.starts_with("mock board on"))
    {
        let left = deadline.saturating_duration_since(Instant::now());
        lines.push(rx.recv_timeout(left).expect("the mock board didn't start"));
    }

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
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        if let Ok(l) = rx.recv_timeout(Duration::from_millis(200)) {
            lines.push(l);
        }
    }
    drop(companion);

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
