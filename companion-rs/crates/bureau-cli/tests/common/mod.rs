//! Starting the Python mock board as a separate process, for the tests that run against it.
//! Needs uv: BUREAU_MOCK_BOARD overrides the command (default:
//! `uv run --project <repo>/companion bureau-mock-board`).

#![allow(dead_code)] // each test file uses part of this

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Kills the child on drop. On Unix the mock board (`group`) runs in its own process group and
/// the whole group goes: `uv run` starts python as a child, and one left behind would hold the
/// test's pipes open forever. The companion is killed by its pid alone, never as a group.
pub struct Kill {
    pub child: Child,
    #[cfg_attr(not(unix), allow(dead_code))]
    pub group: bool,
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

pub struct Mock {
    pub proc: Kill,
    /// The WebSocket port (wss).
    pub port: u16,
    /// The update endpoints' port (https), when asked for.
    pub ota_port: Option<u16>,
    pub tls_dir: PathBuf,
    /// Everything the mock has printed so far.
    pub lines: Vec<String>,
    rx: mpsc::Receiver<String>,
}

impl Mock {
    /// The fingerprint the mock printed for its certificate (`AB12 CD34 ...`).
    pub fn fingerprint(&self) -> String {
        self.lines
            .iter()
            .find_map(|l| l.strip_prefix("certificate fingerprint "))
            .expect("the mock prints its fingerprint")
            .trim()
            .to_string()
    }

    /// Reads whatever the mock has printed since, waiting `wait` for more.
    pub fn drain(&mut self, wait: Duration) {
        let until = Instant::now() + wait;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match self.rx.recv_timeout(left.min(Duration::from_millis(100))) {
                Ok(l) => self.lines.push(l),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break,
            }
        }
    }
}

/// Starts the mock over TLS in `dir` with `extra` arguments and waits until it is listening.
pub fn start_mock(dir: &std::path::Path, ota: bool, extra: &[&str]) -> Mock {
    let tls_dir = dir.join("tls");
    let port = free_port();
    let ota_port = ota.then(free_port);
    let cmd = std::env::var("BUREAU_MOCK_BOARD").unwrap_or_else(|_| {
        format!(
            "uv run --project {} bureau-mock-board",
            repo().join("companion").display()
        )
    });
    let mut parts = cmd.split_whitespace();
    let mut mock = Command::new(parts.next().unwrap());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut mock, 0);
    mock.args(parts)
        .args(["--tls", "--tls-dir"])
        .arg(&tls_dir)
        .args(["--port", &port.to_string()])
        .args(extra)
        .env("PYTHONUNBUFFERED", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    if let Some(p) = ota_port {
        mock.args(["--ota-port", &p.to_string()]);
    }
    let mut proc = Kill {
        child: mock.spawn().expect("start the mock board"),
        group: true,
    };
    let (tx, rx) = mpsc::channel::<String>();
    let stdout = proc.child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let mut lines = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(60); // the first `uv run` may sync
    let ready = |lines: &[String]| {
        lines.iter().any(|l| l.starts_with("mock board on"))
            && (ota_port.is_none() || lines.iter().any(|l| l.starts_with("update endpoints on")))
    };
    while !ready(&lines) {
        let left = deadline.saturating_duration_since(Instant::now());
        lines.push(rx.recv_timeout(left).expect("the mock board didn't start"));
    }
    Mock {
        proc,
        port,
        ota_port,
        tls_dir,
        lines,
        rx,
    }
}
