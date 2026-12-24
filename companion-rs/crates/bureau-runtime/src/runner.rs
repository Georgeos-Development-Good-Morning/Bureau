//! The reconnect loop: connect through the Board link, run a session, tell
//! `Reconnect` how it ended, say and wait what it answers, repeat until cancelled.

use std::path::PathBuf;
use std::sync::Arc;

use bureau_core::config::Config;
use bureau_core::link::{BoardLink, LinkError};
use bureau_core::protocol::{Hello, hello};
use bureau_core::reconnect::Level;
use bureau_core::session;
use bureau_core::telemetry::Telemetry;
use bureau_providers::integration::Upkeep;
use bureau_providers::{StatsFeed, system_late_stats_sources, system_stats_sources};

use std::time::Duration;

use tokio_util::task::AbortOnDropHandle;

use crate::assemble::Assembly;
use crate::reconnect::{Ended, Reconnect};
use crate::{Cancel, Report, Status, Stopped, computer_name, os_name};

/// Opens the OS's counters once, off the async threads and within a limit: a wedged driver
/// call costs one thread and the stats, not the whole companion. The result is shared by every
/// session and every restart of the feed.
async fn open_stats() -> Option<StatsFeed> {
    let work = tokio::task::spawn_blocking(|| {
        let stats = StatsFeed::new(system_stats_sources());
        // The slow ones (the GPU) are probed in the background from here on, while the program
        // connects; `settle` brings them in before `hello`.
        match system_late_stats_sources() {
            Some(late) => stats.with_late(late),
            None => stats,
        }
    });
    match tokio::time::timeout(STATS_OPEN_LIMIT, work).await {
        Ok(Ok(stats)) => Some(stats),
        Ok(Err(e)) => {
            tracing::warn!("couldn't open the stats sources: {e}");
            None
        }
        Err(_) => {
            tracing::warn!(
                "opening the stats sources took over {} s: running without stats",
                STATS_OPEN_LIMIT.as_secs()
            );
            None
        }
    }
}

const STATS_OPEN_LIMIT: Duration = Duration::from_secs(20);

/// How long `hello` waits, after the connection is made, for a stats source still being opened
/// in the background (the GPU). The board gives a new connection 5 s to say hello
/// (hub_server.c PREAUTH_TIMEOUT_US); past this the session goes without that source and the
/// next session has it.
const LATE_SOURCE_WAIT: Duration = Duration::from_secs(2);

fn log(level: Level, text: &str) {
    match level {
        Level::Debug => tracing::debug!("{text}"),
        Level::Info => tracing::info!("{text}"),
        Level::Warn => tracing::warn!("{text}"),
        Level::Error => tracing::error!("{text}"),
    }
}

/// How long a cancelled companion waits for its session's task to be gone (it is aborted, so
/// this is the time to reach its next await) before it says it has stopped and lets the lock go.
const SESSION_GONE_WAIT: Duration = Duration::from_secs(5);

/// Runs until `cancel` fires. The caller holds the lock.
pub(crate) async fn run(
    dir: PathBuf,
    cfg: Config,
    link: BoardLink,
    report: Report,
    telemetry: Arc<Telemetry>,
    cancel: Cancel,
) -> Stopped {
    // Each session's task holds a clone of `alive`. When the loop ends its session's task is
    // aborted (`AbortOnDropHandle`); once every clone is dropped, the session and its feeds are
    // gone, and only then is the end reported and the lock released: two companions never talk
    // to the board at once, even for a moment.
    let (alive, mut gone) = tokio::sync::mpsc::channel::<()>(1);
    let why = run_loop(dir, cfg, link, report, telemetry, cancel, alive).await;
    if tokio::time::timeout(SESSION_GONE_WAIT, gone.recv())
        .await
        .is_err()
    {
        tracing::warn!("the session didn't end in time");
    }
    why
}

/// Runs a job on a blocking thread every `every`, until the handle is dropped. A job that panics
/// is logged and tried again.
fn keep_up(job: Upkeep) -> AbortOnDropHandle<()> {
    AbortOnDropHandle::new(tokio::spawn(async move {
        let mut tick = tokio::time::interval(job.every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let work = job.work.clone();
            if tokio::task::spawn_blocking(move || work()).await.is_err() {
                tracing::warn!("a background job failed; trying again");
            }
        }
    }))
}

async fn run_loop(
    dir: PathBuf,
    cfg: Config,
    link: BoardLink,
    report: Report,
    telemetry: Arc<Telemetry>,
    cancel: Cancel,
    alive: tokio::sync::mpsc::Sender<()>,
) -> Stopped {
    let dir = &dir;
    let mut assembly = tokio::select! {
        stats = open_stats() => Assembly::new(stats, &cfg, dir),
        () = cancel.cancelled() => return Stopped::Cancelled,
    };
    report.integrations(assembly.reports().to_vec());
    // Gone with this function: read the agents' events whether or not a board is signed in.
    let _upkeep: Vec<_> = assembly.upkeep().into_iter().map(keep_up).collect();
    // The Status page asks the lights themselves (the one reader of their `link`).
    if let Some(lights) = assembly.lights() {
        telemetry.set_lights(Arc::new(move || lights.statuses()));
    }
    let mut reconnect = Reconnect::new();
    loop {
        let attempt = async {
            // Opening the stats failed (or timed out) earlier: try again, once per session, and
            // only with someone to sign in as. Unpaired, the attempts come every few seconds, and
            // a wedged driver would keep a thread for each.
            // The token and certificate, read once for this attempt and on a blocking thread
            // (a keychain read can block); a new connection reads them again.
            let mut creds = link.read_credentials().await;
            if !assembly.has_stats() && creds.is_ok() {
                assembly.set_stats(open_stats().await);
                // Opening the stats can take up to STATS_OPEN_LIMIT: read again, so a pairing
                // made meanwhile signs in with its new token, not the one read before.
                creds = link.read_credentials().await;
            }
            let paired = creds.is_ok();
            // Unpaired, `connect` fails at once on the credentials: nothing to announce, so the
            // status stays "can't sign in" and the log isn't filled every few seconds.
            if paired {
                report.set(Status::Connecting);
                tracing::info!("connecting to {}", link.url());
            }
            let (ws, creds) = link.connect_as(creds?).await?;
            reconnect.signing_in(creds.token.expose());
            // Connected before the capabilities are known: a source that is still opening (the
            // GPU) has had all this time, and is waited for only briefly from here.
            assembly.settle_stats(LATE_SOURCE_WAIT).await;
            let parts = assembly.parts();
            let mut caps: Vec<&'static str> = parts.feeds.capabilities();
            caps.extend(&parts.extra_caps);
            let computer = computer_name();
            let h = hello(&Hello {
                token: creds.token.expose(),
                version: env!("CARGO_PKG_VERSION"),
                os: os_name(),
                computer: &computer,
                capabilities: &caps,
                yield_: reconnect.yielding(),
            });
            // Its own task, so a panic in a session is a crash to log and retry, not the end.
            let token = creds.token.expose().to_string();
            let signed_in = report.clone();
            let link = link.clone();
            let extras = parts
                .extras
                .with_telemetry(telemetry.clone())
                .on_welcome(move |w| {
                    signed_in.set(Status::SignedIn {
                        firmware: w.firmware.clone(),
                    });
                    // The keychain can block; nothing waits for this.
                    let (link, creds) = (link.clone(), creds.clone());
                    drop(tokio::task::spawn_blocking(move || link.signed_in(&creds)));
                });
            let feeds = parts.feeds;
            let alive = alive.clone();
            let joined = AbortOnDropHandle::new(tokio::spawn(async move {
                let _alive = alive;
                session::run(ws, h, &token, feeds, extras).await
            }))
            .await;
            Ok::<_, LinkError>(joined)
        };
        let ended = tokio::select! {
            r = attempt => match r {
                Ok(Ok(result)) => Ended::Session {
                    signed_in_for: result.signed_in_for,
                    end: result.end,
                },
                // Never the panic's text (`JoinError` prints it): it was not vetted for what it may carry.
                Ok(Err(_)) => {
                    tracing::error!("the session crashed");
                    Ended::Crashed
                }
                Err(e) => Ended::NoSession(e),
            },
            () = cancel.cancelled() => {
                tracing::info!("stopping");
                return Stopped::Cancelled;
            }
        };
        let next = reconnect.ended(ended);
        for (level, line) in &next.lines {
            log(*level, line);
        }
        report.set(next.status);
        tokio::select! {
            () = tokio::time::sleep(next.wait) => {}
            () = cancel.cancelled() => {
                tracing::info!("stopping");
                return Stopped::Cancelled;
            }
        }
    }
}
