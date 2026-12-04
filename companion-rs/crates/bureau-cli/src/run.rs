//! `bureau run`: connect, run a session, decide what next (reconnect::next_step), repeat.

use std::path::Path;

use bureau_core::config::{BoardConfig, Config};
use bureau_core::credentials::{self, LoadError};
use bureau_core::link::{self, LinkError};
use bureau_core::lock::{ALREADY_RUNNING, InstanceLock, LOCK_NAME};
use bureau_core::protocol::{Hello, hello};
use bureau_core::reconnect::{BACKOFF_START, Level, Outcome, next_step};
use bureau_core::session::{self, End};
use bureau_providers::{StatsFeed, system_late_stats_sources, system_stats_sources};

use crate::assemble::Assembly;
use std::time::Duration;

use crate::{computer_name, os_name};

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

#[derive(Debug, thiserror::Error)]
enum AttemptError {
    #[error(transparent)]
    Credentials(#[from] LoadError),
    #[error(transparent)]
    Link(#[from] LinkError),
}

/// How long to wait before reading unusable saved credentials again (app.py's credentials state).
const CREDENTIALS_RETRY: Duration = Duration::from_secs(5);

/// Ctrl-C. If the signal can't be listened for, it never fires: no error is a reason to stop.
async fn interrupted() {
    match tokio::signal::ctrl_c().await {
        Ok(()) => {}
        Err(e) => {
            tracing::debug!("can't listen for Ctrl-C: {e}");
            std::future::pending::<()>().await;
        }
    }
}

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

pub async fn run(dir: &Path, board: &BoardConfig, cfg: &Config) -> std::process::ExitCode {
    // The working folder moves to the system folder next, so a relative config folder is made
    // absolute first.
    let dir = &std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    bureau_providers::harden_process();
    let _lock = match InstanceLock::acquire(&dir.join(LOCK_NAME)) {
        Ok(Some(l)) => l,
        Ok(None) => {
            eprintln!("{ALREADY_RUNNING}");
            return std::process::ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("couldn't take the companion lock: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let mut assembly = Assembly::new(open_stats().await, cfg, dir);
    let mut delay = BACKOFF_START;
    let mut yielding = false;
    let mut last_token: Option<String> = None;
    let mut last_busy: Option<String> = None;
    let mut last_credentials_error: Option<String> = None;
    loop {
        let attempt = async {
            let creds = credentials::load(dir)?;
            let changed = last_token
                .as_deref()
                .is_some_and(|t| t != creds.token.expose());
            last_token = Some(creds.token.expose().to_string());
            // Opening the stats failed (or timed out) earlier: try again, once per session.
            if !assembly.has_stats() {
                assembly.set_stats(open_stats().await);
            }
            tracing::info!("connecting to {}", link::url(&board.host, board.tls_port));
            let ws = link::connect(&board.host, board.tls_port, &creds).await?;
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
            let (feeds, extras) = (parts.feeds, parts.extras);
            let joined =
                tokio::spawn(async move { session::run(ws, h, &token, feeds, extras).await }).await;
            Ok::<_, AttemptError>((joined, changed))
        };
        let (outcome, session_len, text, changed, welcomed) = tokio::select! {
            r = attempt => match r {
                Ok((Ok(result), changed)) => {
                    let welcomed = result.welcome.is_some();
                    let (o, t) = match result.end {
                        End::Closed => (Outcome::Closed, "the board closed the connection".to_string()),
                        End::Busy(who) => (Outcome::Busy, who),
                        End::Refused(code) => (Outcome::Auth, format!("refused: {code}")),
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
                Err(AttemptError::Link(e @ LinkError::Certificate)) => {
                    (Outcome::Certificate, None, e.to_string(), false, false)
                }
                Err(AttemptError::Link(e)) => (Outcome::Lost, None, e.to_string(), false, false),
                // Not the board's refusal: there is nothing to retry against yet. Say it once,
                // look again soon (the person may be pairing right now).
                Err(AttemptError::Credentials(e)) => {
                    let text = format!("can't sign in: {e}");
                    if last_credentials_error.as_deref() != Some(&text) {
                        tracing::warn!("{text}");
                        last_credentials_error = Some(text);
                    }
                    tokio::select! {
                        () = tokio::time::sleep(CREDENTIALS_RETRY) => continue,
                        () = interrupted() => {
                            tracing::info!("stopping");
                            return std::process::ExitCode::SUCCESS;
                        }
                    }
                }
            },
            () = interrupted() => {
                tracing::info!("stopping");
                return std::process::ExitCode::SUCCESS;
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
        yielding = step.keep_yielding;
        delay = step.delay;
        tokio::select! {
            () = tokio::time::sleep(step.sleep) => {}
            () = interrupted() => return std::process::ExitCode::SUCCESS,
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
