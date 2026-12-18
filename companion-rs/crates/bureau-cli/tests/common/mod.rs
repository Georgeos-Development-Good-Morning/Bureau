//! Starting the mock board (`crates/bureau-mock-board`) as a separate process, for the tests that
//! run against it. No Python: the binary is the one cargo builds
//! (`cargo build --workspace --bins` runs here, once per test process: `CARGO_BIN_EXE_*` only
//! exists for a package's own binaries, and the mock board is a package of its own, free of the
//! companion's code. The whole workspace is built, not `-p bureau-mock-board`, because with
//! resolver 3 the features of a single package differ from the unified ones of `cargo test
//! --workspace`, and the build would redo work instead of finding it fresh.)
//! BUREAU_MOCK_BOARD overrides the command (it may carry arguments).

#![allow(dead_code)] // each test file uses part of this

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// The port in a line like `mock board on wss://127.0.0.1:41519/ws` (the mock binds port 0 and
/// says which one it got, so no port is picked here and then lost to another process).
fn port_in(line: &str) -> Option<u16> {
    line.rsplit_once(':')?
        .1
        .trim_end_matches("/ws")
        .trim()
        .parse()
        .ok()
}

/// Kills the child on drop. On Unix the mock board (`group`) runs in its own process group and
/// the whole group goes, so nothing it started can be left holding the test's pipes open. The
/// companion is killed by its pid alone, never as a group.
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

/// The mock board's executable, built first if need be (cargo says where it put it, so this
/// holds for any target directory layout). Once per test process.
pub fn mock_binary() -> PathBuf {
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let mut build = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
        build
            .args([
                "build",
                "--quiet",
                "--workspace",
                "--bins",
                "--message-format=json",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stderr(Stdio::inherit());
        if !cfg!(debug_assertions) {
            build.arg("--release");
        }
        let out = build.output().expect("run cargo");
        assert!(out.status.success(), "building bureau-mock-board failed");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|m| {
                m["reason"] == "compiler-artifact" && m["target"]["name"] == "bureau-mock-board"
            })
            .find_map(|m| m["executable"].as_str().map(PathBuf::from))
            .expect("cargo reports the mock board's executable")
    })
    .clone()
}

/// Starts the mock over TLS in `dir` with `extra` arguments and waits until it is listening.
pub fn start_mock(dir: &std::path::Path, ota: bool, extra: &[&str]) -> Mock {
    let tls_dir = dir.join("tls");
    let cmd =
        std::env::var("BUREAU_MOCK_BOARD").unwrap_or_else(|_| mock_binary().display().to_string());
    let mut parts = cmd.split_whitespace();
    let mut mock = Command::new(parts.next().unwrap());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut mock, 0);
    mock.args(parts)
        .args(["--tls", "--tls-dir"])
        .arg(&tls_dir)
        .args(["--port", "0"])
        .args(extra)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    if ota {
        mock.args(["--ota-port", "0"]);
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
    let deadline = Instant::now() + Duration::from_secs(30);
    let ready = |lines: &[String]| {
        lines.iter().any(|l| l.starts_with("mock board on"))
            && (!ota || lines.iter().any(|l| l.starts_with("update endpoints on")))
    };
    while !ready(&lines) {
        let left = deadline.saturating_duration_since(Instant::now());
        lines.push(rx.recv_timeout(left).expect("the mock board didn't start"));
    }
    let port_of = |prefix: &str| {
        lines
            .iter()
            .find(|l| l.starts_with(prefix))
            .and_then(|l| port_in(l))
            .unwrap_or_else(|| panic!("no port in the mock's {prefix:?} line: {lines:?}"))
    };
    let port = port_of("mock board on");
    let ota_port = ota.then(|| port_of("update endpoints on"));
    Mock {
        proc,
        port,
        ota_port,
        tls_dir,
        lines,
        rx,
    }
}
