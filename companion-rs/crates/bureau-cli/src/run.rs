//! `bureau run`: connect, run a session, decide what next (reconnect::next_step), repeat.

use std::path::Path;

use bureau_core::config::BoardConfig;
use bureau_core::credentials::{self, LoadError};
use bureau_core::feed::Feed;
use bureau_core::link::{self, LinkError};
use bureau_core::lock::{ALREADY_RUNNING, InstanceLock, LOCK_NAME};
use bureau_core::protocol::{Hello, hello};
use bureau_core::reconnect::{BACKOFF_START, Level, Outcome, next_step};
use bureau_core::session::{self, End};
use bureau_providers::{StatsFeed, system_stats};

use crate::{computer_name, os_name};

fn make_feeds() -> Vec<Box<dyn Feed>> {
    vec![Box::new(StatsFeed::new(system_stats()))]
}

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

pub async fn run(dir: &Path, board: &BoardConfig) -> std::process::ExitCode {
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
    let mut delay = BACKOFF_START;
    let mut yielding = false;
    let mut last_token: Option<String> = None;
    loop {
        let attempt = async {
            let creds = credentials::load(dir)?;
            let changed = last_token
                .as_deref()
                .is_some_and(|t| t != creds.token.expose());
            last_token = Some(creds.token.expose().to_string());
            let feeds = make_feeds();
            let caps: Vec<&'static str> = feeds.iter().flat_map(|f| f.capabilities()).collect();
            let computer = computer_name();
            let h = hello(&Hello {
                token: creds.token.expose(),
                version: env!("CARGO_PKG_VERSION"),
                os: os_name(),
                computer: &computer,
                capabilities: &caps,
                yield_: yielding,
            });
            tracing::info!("connecting to {}", link::url(&board.host, board.tls_port));
            let ws = link::connect(&board.host, board.tls_port, &creds).await?;
            let result = session::run(ws, h, creds.token.expose(), feeds).await;
            Ok::<_, AttemptError>((result, changed))
        };
        let (outcome, session_len, text, changed) = tokio::select! {
            r = attempt => match r {
                Ok((result, changed)) => {
                    if let Some(w) = &result.welcome {
                        tracing::info!(
                            "connected to board (firmware {})",
                            w.firmware.as_deref().unwrap_or("?")
                        );
                    }
                    let (o, t) = match result.end {
                        End::Closed => (Outcome::Closed, "the board closed the connection".to_string()),
                        End::Busy(who) => (Outcome::Busy, who),
                        End::Refused(code) => (Outcome::Auth, format!("refused: {code}")),
                        End::Lost(why) => (Outcome::Lost, why),
                    };
                    (o, result.signed_in_for, t, changed)
                }
                // Only the pinned verifier refusing the board's certificate is "pair again".
                Err(AttemptError::Link(e @ LinkError::Certificate)) => {
                    (Outcome::Certificate, None, e.to_string(), false)
                }
                Err(AttemptError::Link(e)) => (Outcome::Lost, None, e.to_string(), false),
                Err(AttemptError::Credentials(e)) => (Outcome::Auth, None, e.to_string(), false),
            },
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("stopping");
                return std::process::ExitCode::SUCCESS;
            }
        };
        let step = next_step(outcome, delay, session_len, yielding, changed, &text);
        let line = if step.detail.is_empty() || outcome == Outcome::Busy {
            text
        } else {
            format!("{text}: {}", step.detail)
        };
        log(step.level, &line);
        if outcome == Outcome::Busy && !yielding {
            tracing::info!(
                "waiting for the other companion to stop (checking every {} s)",
                step.sleep.as_secs()
            );
        }
        yielding = step.keep_yielding;
        delay = step.delay;
        tokio::select! {
            () = tokio::time::sleep(step.sleep) => {}
            _ = tokio::signal::ctrl_c() => return std::process::ExitCode::SUCCESS,
        }
    }
}
