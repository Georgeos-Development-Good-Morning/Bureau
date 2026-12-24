//! The Runtime (GLOSSARY.md): one running companion on this computer. Both programs are shells
//! over it: the `bureau` command line (`bureau run`) and the tray app (`Bureau.exe`).
//!
//! The interface is small: `start` with the config folder, what config.toml says and a cancel
//! signal; get back a `Running` that says what it is doing and why (`Status`), what the session
//! and its feeds are doing (`Running::live`), and how it ended (`Stopped`). Behind it:
//!
//! - the one-companion rule: `companion.lock` is taken here and nowhere else, and "another
//!   companion is already running" is a `Stopped` reason, never a line on stderr;
//! - the reconnect loop (`runner`): the Board link and the session; what to show, log and wait
//!   for after each ending is `reconnect`'s;
//! - the assembly of a session's feeds (`assemble`);
//! - the internet adapters, the real `web::WebGet` doors (`web_http`, `github_http`,
//!   `calendar_http`, `uptime_http`); all but the last share one `http_exchange`. `reach_tcp` opens
//!   the Internet view's sample connections and sends nothing.
//!
//! Terminal concerns stay with the command line: Ctrl-C (it cancels), printing, exit codes.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bureau_core::config::Config;
use bureau_core::link::{BoardLink, LinkError};
use bureau_core::lock::{InstanceLock, LOCK_NAME, already_running};
use bureau_core::telemetry::{Snapshot, Telemetry};
use bureau_providers::integration::Report as IntegrationReport;
use tokio::sync::watch;

pub mod assemble;
pub mod calendar_http;
pub mod github_http;
mod http_exchange;
mod reach_tcp;
mod reconnect;
mod redirects;
mod runner;
#[cfg(test)]
mod secrets_audit;
pub mod standing;
pub mod uptime_http;
pub mod web_http;

/// The cancel signal: cancelling it ends the companion (the session closes, the feeds stop, the
/// lock is released) and `Running` reports `Stopped::Cancelled`.
pub type Cancel = tokio_util::sync::CancellationToken;

/// What the companion is doing, and why when it isn't signed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// The lock is taken; the OS's counters are opening.
    Starting,
    /// Connecting to the board and signing in.
    Connecting,
    /// Signed in: the feeds are running.
    SignedIn { firmware: Option<String> },
    /// Another companion has the board (as the board describes it); this one waits for it to
    /// stop, asking again every 10 s.
    Busy(String),
    /// It can't sign in until something changes on this computer: not paired, pair again (the
    /// board refused the token, or its certificate isn't the pinned one), the keychain. It keeps
    /// looking, so a pairing done meanwhile is picked up.
    CantSignIn(LinkError),
    /// The board is unreachable, or the session ended (why); trying again soon.
    Retrying(String),
    /// It has ended.
    Stopped(Stopped),
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Status::Starting => f.write_str("starting"),
            Status::Connecting => f.write_str("connecting to the board"),
            Status::SignedIn { firmware } => write!(
                f,
                "signed in (board firmware {})",
                firmware.as_deref().unwrap_or("?")
            ),
            Status::Busy(who) => f.write_str(who),
            Status::CantSignIn(e) => write!(f, "can't sign in: {e}"),
            Status::Retrying(why) => write!(f, "{why}; trying again"),
            Status::Stopped(why) => write!(f, "stopped: {why}"),
        }
    }
}

/// Why the companion ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stopped {
    /// The cancel signal fired (Ctrl-C, Pause, Quit).
    Cancelled,
    /// Another companion on this computer holds `companion.lock`: nothing was started.
    AlreadyRunning,
    /// `companion.lock` couldn't be taken (why): nothing was started.
    Lock(String),
    /// The loop itself failed (a bug; why).
    Crashed(String),
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stopped::Cancelled => f.write_str("stopped"),
            Stopped::AlreadyRunning => f.write_str(&already_running()),
            Stopped::Lock(why) => write!(f, "couldn't take the companion lock: {why}"),
            Stopped::Crashed(why) => write!(f, "the companion stopped unexpectedly: {why}"),
        }
    }
}

/// A started companion; its clones watch the same one. Dropping it does not stop it: cancel the
/// signal (or drop the Tokio runtime it runs on).
#[derive(Clone)]
pub struct Running {
    /// The host this companion reaches the board at (what it started with, not what config.toml
    /// says now).
    board_host: Arc<str>,
    status: watch::Receiver<Status>,
    telemetry: Arc<Telemetry>,
    integrations: Integrations,
}

/// What opening each integration said, once the assembly is made.
type Integrations = Arc<Mutex<Vec<IntegrationReport>>>;

impl Running {
    /// What it is doing now.
    pub fn status(&self) -> Status {
        self.status.borrow().clone()
    }

    /// The board's host as this companion reaches it; empty for a stand-in.
    pub fn board_host(&self) -> &str {
        &self.board_host
    }

    /// Every change of `status`, as it happens.
    pub fn updates(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    /// The session and its feeds now, for the settings window's Status page: since when it is
    /// signed in, each feed's last read and trouble, the lights' states.
    pub fn live(&self) -> Snapshot {
        self.telemetry.snapshot_now()
    }

    /// What each integration does, or why it is absent (not configured, not available on this
    /// computer), in `hello`'s order; empty until the companion has opened them, after `Starting`.
    pub fn integrations(&self) -> Vec<IntegrationReport> {
        self.integrations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Waits for it to end and says why. A runtime dropped under it counts as cancelled.
    pub async fn stopped(&self) -> Stopped {
        let mut rx = self.status.clone();
        loop {
            if let Status::Stopped(why) = &*rx.borrow_and_update() {
                return why.clone();
            }
            if rx.changed().await.is_err() {
                return match &*rx.borrow() {
                    Status::Stopped(why) => why.clone(),
                    _ => Stopped::Cancelled,
                };
            }
        }
    }
}

/// Starts the companion for the config folder `dir` and its config, on the current Tokio
/// runtime, reaching the board of `[board]`. Returns at once: when another companion holds the
/// lock the status is already `Stopped(AlreadyRunning)`.
pub fn start(dir: &Path, config: Config, cancel: Cancel) -> Running {
    let link = BoardLink::new(&absolute(dir), &config.board);
    start_with(dir, config, link, cancel)
}

/// `start`, reaching the board through `link` (`--host`/`--port`, or test credentials).
pub fn start_with(dir: &Path, config: Config, link: BoardLink, cancel: Cancel) -> Running {
    let host: Arc<str> = link.host().into();
    let mut running = run_under_lock(dir, cancel, move |dir, report, telemetry, cancel| {
        runner::run(dir, config, link, report, telemetry, cancel)
    });
    running.board_host = host;
    running
}

/// What the loop is given to say what it is doing.
#[derive(Clone)]
pub struct Report {
    status: Arc<watch::Sender<Status>>,
    integrations: Integrations,
}

impl Report {
    /// Says `status`, unless it is already the one said (a repeat wakes no one).
    pub fn set(&self, status: Status) {
        self.status.send_if_modified(|now| {
            if *now == status {
                false
            } else {
                *now = status;
                true
            }
        });
    }

    /// Says what opening the integrations said (`Running::integrations`).
    pub fn integrations(&self, reports: Vec<IntegrationReport>) {
        *self.integrations.lock().unwrap_or_else(|e| e.into_inner()) = reports;
    }
}

/// The one-companion rule and the handle around `body`, which does the companion's work until
/// it is cancelled and says why it ended. `start` runs the reconnect loop here; a program's
/// tests may run a stand-in under the same rule (the tray's pause and resume).
pub fn run_under_lock<F, Fut>(dir: &Path, cancel: Cancel, body: F) -> Running
where
    F: FnOnce(PathBuf, Report, Arc<Telemetry>, Cancel) -> Fut,
    Fut: std::future::Future<Output = Stopped> + Send + 'static,
{
    // The working folder moves to the system folder next, so a relative config folder is made
    // absolute first.
    let dir = absolute(dir);
    bureau_providers::harden_process();
    let (tx, rx) = watch::channel(Status::Starting);
    let integrations = Integrations::default();
    let report = Report {
        status: Arc::new(tx),
        integrations: integrations.clone(),
    };
    let telemetry = Arc::new(Telemetry::default());
    let lock = match InstanceLock::acquire_to_run(&dir.join(LOCK_NAME)) {
        Ok(Some(l)) => l,
        Ok(None) => {
            report.set(Status::Stopped(Stopped::AlreadyRunning));
            return Running {
                board_host: Arc::from(""),
                status: rx,
                telemetry,
                integrations,
            };
        }
        Err(e) => {
            report.set(Status::Stopped(Stopped::Lock(e.to_string())));
            return Running {
                board_host: Arc::from(""),
                status: rx,
                telemetry,
                integrations,
            };
        }
    };
    let work = body(dir, report.clone(), telemetry.clone(), cancel);
    tokio::spawn(async move {
        // Its own task, so a panic in the loop is a reason to report, not a silent end.
        // Never the panic's text (`JoinError` prints it): it was not vetted for what it may carry.
        let why = tokio::spawn(work).await.unwrap_or_else(|_| {
            tracing::error!("the companion crashed");
            Stopped::Crashed("the companion crashed; see the log".into())
        });
        // Held for as long as the companion runs, and let go before the end is reported: who
        // hears "stopped" may start another at once.
        drop(lock);
        report.set(Status::Stopped(why));
    });
    Running {
        board_host: Arc::from(""),
        status: rx,
        telemetry,
        integrations,
    }
}

fn absolute(dir: &Path) -> PathBuf {
    std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf())
}

/// This computer's name for `hello` (the board shows it), without a domain.
pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "computer".into())
        .split('.')
        .next()
        .unwrap_or("computer")
        .to_string()
}

pub fn os_name() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

/// The GitHub token ($BUREAU_GITHUB_TOKEN, else the keychain's `github-token`): the releases of
/// the private repository need it, so every release check reads it, whether or not config.toml
/// has `[github]` (only the GitHub tab needs that section). Never printed.
pub fn github_token() -> String {
    bureau_core::secrets::system()
        .value(&bureau_core::secrets::GITHUB)
        .expose()
        .to_string()
}
