//! The reconnect loop (app.py's main loop): connect through the Board link, run a session,
//! decide what next (`reconnect::next_step`), say so (`Report`), repeat until cancelled.

use std::path::PathBuf;
use std::sync::Arc;

use bureau_core::config::Config;
use bureau_core::link::{BoardLink, LinkError};
use bureau_core::protocol::{Hello, hello};
use bureau_core::reconnect::{BACKOFF_START, Level, Outcome, next_step};
use bureau_core::session::{self, End};
use bureau_core::telemetry::Telemetry;
use bureau_providers::{StatsFeed, system_late_stats_sources, system_stats_sources};

use std::time::Duration;

use tokio_util::task::AbortOnDropHandle;

use crate::assemble::Assembly;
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

fn log(level: Option<Level>, text: &str) {
    match level {
        Some(Level::Debug) => tracing::debug!("{text}"),
        Some(Level::Info) => tracing::info!("{text}"),
        Some(Level::Warn) => tracing::warn!("{text}"),
        Some(Level::Error) => tracing::error!("{text}"),
        None => {}
    }
}

/// How long to wait before reading unusable saved credentials again (app.py's credentials state).
const CREDENTIALS_RETRY: Duration = Duration::from_secs(5);

/// How long a cancelled companion waits for its session's task to be gone (it is aborted, so
/// this is the time to reach its next await) before it says it has stopped and lets the lock go.
const SESSION_GONE_WAIT: Duration = Duration::from_secs(5);

/// A welcome means the other companion let go of the board (or there never was one), so the
/// deferring ends. Returns the new `yielding` and whether to say so (app.py clears `_yielding`
/// when `welcome` arrives).
fn after_session(yielding: bool, welcomed: bool) -> (bool, bool) {
    if welcomed {
        (false, yielding)
    } else {
        (yielding, false)
    }
}

/// The level for a "busy" line: loud when it is news, quiet when the same companion is still
/// there. `last` is the previous busy text, kept only while the board stays busy.
fn busy_level(last: &mut Option<String>, who: &str) -> Level {
    let repeat = last.as_deref() == Some(who);
    *last = Some(who.to_string());
    if repeat { Level::Debug } else { Level::Warn }
}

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
    // The Status page asks the lights themselves (the one reader of their `link`).
    if let Some(lights) = assembly.lights() {
        telemetry.set_lights(Arc::new(move || lights.statuses()));
    }
    let mut delay = BACKOFF_START;
    let mut yielding = false;
    let mut last_token: Option<String> = None;
    let mut last_busy: Option<String> = None;
    let mut last_credentials_error: Option<String> = None;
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
            let changed = last_token
                .as_deref()
                .is_some_and(|t| t != creds.token.expose());
            last_token = Some(creds.token.expose().to_string());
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
                yield_: yielding,
            });
            // Its own task, so a panic in a session is a crash to log and retry, not the end.
            let token = creds.token.expose().to_string();
            let signed_in = report.clone();
            let extras = parts
                .extras
                .with_telemetry(telemetry.clone())
                .on_welcome(move |w| {
                    signed_in.set(Status::SignedIn {
                        firmware: w.firmware.clone(),
                    });
                });
            let feeds = parts.feeds;
            let alive = alive.clone();
            let joined = AbortOnDropHandle::new(tokio::spawn(async move {
                let _alive = alive;
                session::run(ws, h, &token, feeds, extras).await
            }))
            .await;
            Ok::<_, LinkError>((joined, changed))
        };
        let mut refused: Option<String> = None;
        let (outcome, session_len, text, changed, welcomed) = tokio::select! {
            r = attempt => match r {
                Ok((Ok(result), changed)) => {
                    let welcomed = result.welcome.is_some();
                    let (o, t) = match result.end {
                        End::Closed => (Outcome::Closed, "the board closed the connection".to_string()),
                        End::Busy(who) => (Outcome::Busy, who),
                        End::Refused(code) => {
                            refused = Some(code.clone());
                            (Outcome::Auth, format!("refused: {code}"))
                        }
                        End::Lost(why) => (Outcome::Lost, why),
                    };
                    (o, result.signed_in_for, t, changed, welcomed)
                }
                Ok((Err(e), changed)) => (
                    Outcome::Crashed,
                    None,
                    format!("the session crashed: {e}"),
                    changed,
                    false,
                ),
                // Only the pinned verifier refusing the board's certificate is "pair again".
                Err(e @ LinkError::Certificate) => {
                    (Outcome::Certificate, None, e.to_string(), false, false)
                }
                // Not the board's refusal: there is nothing to retry against yet. Say it once,
                // look again soon (the person may be pairing right now).
                Err(e) if e.is_credentials() => {
                    let text = format!("can't sign in: {e}");
                    if last_credentials_error.as_deref() != Some(&text) {
                        tracing::warn!("{text}");
                        last_credentials_error = Some(text);
                    }
                    report.set(Status::CantSignIn(e));
                    tokio::select! {
                        () = tokio::time::sleep(CREDENTIALS_RETRY) => continue,
                        () = cancel.cancelled() => {
                            tracing::info!("stopping");
                            return Stopped::Cancelled;
                        }
                    }
                }
                Err(e) => (Outcome::Lost, None, e.to_string(), false, false),
            },
            () = cancel.cancelled() => {
                tracing::info!("stopping");
                return Stopped::Cancelled;
            }
        };
        last_credentials_error = None;
        let (now_yielding, announce) = after_session(yielding, welcomed);
        if announce {
            tracing::info!("the other companion stopped; this one has the board again");
        }
        yielding = now_yielding;
        let step = next_step(outcome, delay, session_len, yielding, changed, &text);
        let line = if step.detail.is_empty() || outcome == Outcome::Busy {
            text.clone()
        } else {
            format!("{text}: {}", step.detail)
        };
        let mut level = step.level;
        let mut news = false;
        if outcome == Outcome::Busy {
            let l = busy_level(&mut last_busy, &text);
            news = l != Level::Debug;
            level = level.map(|_| l);
        } else {
            last_busy = None;
        }
        log(level, &line);
        if news && !yielding {
            tracing::info!(
                "waiting for the other companion to stop (checking every {} s)",
                step.sleep.as_secs()
            );
        }
        report.set(match outcome {
            Outcome::Busy => Status::Busy(text),
            Outcome::Auth => Status::CantSignIn(LinkError::Refused(refused.unwrap_or_default())),
            Outcome::Certificate => Status::CantSignIn(LinkError::Certificate),
            Outcome::Closed | Outcome::Lost | Outcome::Crashed => Status::Retrying(text),
        });
        yielding = step.keep_yielding;
        delay = step.delay;
        tokio::select! {
            () = tokio::time::sleep(step.sleep) => {}
            () = cancel.cancelled() => return Stopped::Cancelled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_welcome_ends_the_yielding() {
        assert_eq!(after_session(true, true), (false, true));
        assert_eq!(after_session(false, true), (false, false));
        // no welcome (still busy, or the link failed): keep deferring, say nothing
        assert_eq!(after_session(true, false), (true, false));
        assert_eq!(after_session(false, false), (false, false));
    }

    #[test]
    fn a_repeated_busy_is_not_news() {
        let mut last = None;
        assert_eq!(busy_level(&mut last, "A on PC"), Level::Warn);
        assert_eq!(busy_level(&mut last, "A on PC"), Level::Debug);
        assert_eq!(busy_level(&mut last, "B on PC"), Level::Warn);
        assert_eq!(busy_level(&mut last, "B on PC"), Level::Debug);
    }
}
