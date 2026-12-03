//! One connection's life after the link is up: hello, welcome, then feeds out and board messages in.

use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as Ws;

use crate::feed::{Feed, log_troubles, run_feeds};
use crate::link::BoardSocket;
use crate::protocol::{Message, Reply, Welcome, classify_reply};
use crate::text::{printable, scrub};

pub const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// The board closed the connection, or we stopped.
    Closed,
    /// Another companion has the board (`replaced` or `busy`); the text says who.
    Busy(String),
    /// The board refused our hello (`bad_token`, ...).
    Refused(String),
    /// The connection broke, or the board said something that isn't the protocol.
    Lost(String),
}

pub struct SessionResult {
    pub end: End,
    /// How long we were signed in; None if the board never welcomed us.
    pub signed_in_for: Option<Duration>,
    pub welcome: Option<Welcome>,
}

fn describe_busy(code: &str, by: &str) -> String {
    let who = if by.is_empty() {
        "another companion".to_string()
    } else {
        format!("another companion (on {by})")
    };
    let verb = if code == "replaced" {
        "took over"
    } else {
        "is using"
    };
    format!("{who} {verb} the board")
}

pub async fn run(
    mut ws: BoardSocket,
    hello: Message,
    token: &str,
    feeds: Vec<Box<dyn Feed>>,
) -> SessionResult {
    let not_signed_in = |end| SessionResult {
        end,
        signed_in_for: None,
        welcome: None,
    };
    if ws.send(Ws::text(hello.encode())).await.is_err() {
        return not_signed_in(End::Lost("the board closed the connection".into()));
    }
    // The answer to hello, skipping ping/pong, within one 5 s deadline.
    let deadline = tokio::time::Instant::now() + HELLO_TIMEOUT;
    let first = loop {
        match tokio::time::timeout_at(deadline, ws.next()).await {
            Ok(Some(Ok(Ws::Ping(_) | Ws::Pong(_)))) => {}
            Ok(Some(Ok(Ws::Text(t)))) => break t.to_string(),
            Ok(Some(Ok(Ws::Binary(_)))) => {
                return not_signed_in(End::Lost("expected welcome, got a binary frame".into()));
            }
            Ok(Some(Ok(_))) | Ok(None) => {
                return not_signed_in(End::Lost("the board closed the connection".into()));
            }
            Ok(Some(Err(e))) => return not_signed_in(End::Lost(e.to_string())),
            Err(_) => return not_signed_in(End::Lost("no answer to hello within 5 s".into())),
        }
    };
    let welcome = match Message::decode(&first).map(|m| classify_reply(&m)) {
        Ok(Reply::Welcome(w)) => w,
        Ok(Reply::Busy { code, by }) => return not_signed_in(End::Busy(describe_busy(&code, &by))),
        Ok(Reply::Refused { code }) => return not_signed_in(End::Refused(scrub(&code, &[token]))),
        Ok(Reply::Unexpected(t)) => {
            return not_signed_in(End::Lost(format!("expected welcome, got {t}")));
        }
        Err(e) => return not_signed_in(End::Lost(e.to_string())),
    };
    tracing::info!(
        "connected to board (firmware {})",
        welcome.firmware.as_deref().unwrap_or("?")
    );
    let started = Instant::now();
    let (tx, mut rx) = mpsc::channel::<Message>(32);
    let feeds_task = tokio::spawn(run_feeds(feeds, tx, log_troubles()));
    let end = loop {
        tokio::select! {
            out = rx.recv() => {
                let Some(msg) = out else { break End::Closed };
                if let Err(e) = ws.send(Ws::text(msg.encode())).await {
                    break End::Lost(e.to_string());
                }
            }
            incoming = ws.next() => match incoming {
                None => break End::Closed,
                Some(Err(e)) => break End::Lost(e.to_string()),
                Some(Ok(Ws::Close(_))) => break End::Closed,
                Some(Ok(Ws::Text(text))) => match Message::decode(&text) {
                    Ok(m) => match classify_reply(&m) {
                        Reply::Busy { code, by } => break End::Busy(describe_busy(&code, &by)),
                        _ if m.kind == "diag" => tracing::debug!(
                            "board diag: firmware {}",
                            m.data
                                .get("firmware")
                                .and_then(|v| v.as_str())
                                .map(|s| printable(s, 32))
                                .unwrap_or_default()
                        ),
                        _ => {} // M0 ignores the rest (actions arrive in M1)
                    },
                    Err(e) => tracing::warn!("bad message from board: {e}"),
                },
                Some(Ok(_)) => {} // ping/pong are answered by tungstenite; binary isn't expected
            }
        }
    };
    drop(rx);
    feeds_task.abort();
    let _ = tokio::time::timeout(Duration::from_secs(2), ws.close(None)).await;
    SessionResult {
        end,
        signed_in_for: Some(started.elapsed()),
        welcome: Some(welcome),
    }
}
