//! One connection's life after the link is up: hello, welcome, then feeds out and board messages in.

use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::Message as Ws;

use crate::feed::{Feed, log_troubles, run_feeds};
use crate::protocol::{Message, Reply, Welcome, classify_reply};
use crate::text::printable;

pub const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// A WebSocket ping every 20 s, and the board is lost when nothing at all (a pong included) has
/// arrived for 40 s: Python websockets' ping_interval and ping_timeout (20 and 20).
pub const PING_EVERY: Duration = Duration::from_secs(20);
pub const SILENCE_LIMIT: Duration = Duration::from_secs(40);
/// One frame must be accepted by the connection within this, or the board is lost.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(10);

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

async fn send<S>(ws: &mut S, frame: Ws) -> Result<(), String>
where
    S: Sink<Ws, Error = WsError> + Unpin,
{
    match tokio::time::timeout(SEND_TIMEOUT, ws.send(frame)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err(format!(
            "the board stopped accepting data for {} s",
            SEND_TIMEOUT.as_secs()
        )),
    }
}

pub async fn run<S>(ws: S, hello: Message, token: &str, feeds: Vec<Box<dyn Feed>>) -> SessionResult
where
    S: Stream<Item = Result<Ws, WsError>> + Sink<Ws, Error = WsError> + Unpin,
{
    run_with(ws, hello, token, move |tx| {
        tokio::spawn(run_feeds(feeds, tx, log_troubles()))
    })
    .await
}

/// `run`, with whatever produces the outgoing messages (`start`, given the channel's sender) left
/// to the caller, so tests can drive the connection without feeds.
async fn run_with<S>(
    mut ws: S,
    hello: Message,
    token: &str,
    start: impl FnOnce(mpsc::Sender<Message>) -> JoinHandle<()>,
) -> SessionResult
where
    S: Stream<Item = Result<Ws, WsError>> + Sink<Ws, Error = WsError> + Unpin,
{
    let not_signed_in = |end| SessionResult {
        end,
        signed_in_for: None,
        welcome: None,
    };
    if let Err(e) = send(&mut ws, Ws::text(hello.encode())).await {
        return not_signed_in(End::Lost(e));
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
    let welcome = match Message::decode(&first).map(|m| classify_reply(&m, &[token])) {
        Ok(Reply::Welcome(w)) => w,
        Ok(Reply::Busy { code, by }) => return not_signed_in(End::Busy(describe_busy(&code, &by))),
        Ok(Reply::Refused { code }) => return not_signed_in(End::Refused(code)),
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
    let feeds_task = start(tx);
    let mut ping = tokio::time::interval_at(started + PING_EVERY, PING_EVERY);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_heard = started;
    let end = loop {
        tokio::select! {
            out = rx.recv() => {
                let Some(msg) = out else { break End::Closed };
                if let Err(e) = send(&mut ws, Ws::text(msg.encode())).await {
                    break End::Lost(e);
                }
            }
            _ = ping.tick() => {
                if let Err(e) = send(&mut ws, Ws::Ping(Default::default())).await {
                    break End::Lost(e);
                }
            }
            () = tokio::time::sleep_until(last_heard + SILENCE_LIMIT) => {
                break End::Lost(format!(
                    "no answer from the board for {} s",
                    SILENCE_LIMIT.as_secs()
                ));
            }
            incoming = ws.next() => {
                if matches!(incoming, Some(Ok(_))) {
                    last_heard = Instant::now();
                }
                match incoming {
                None => break End::Closed,
                Some(Err(e)) => break End::Lost(e.to_string()),
                Some(Ok(Ws::Close(_))) => break End::Closed,
                Some(Ok(Ws::Text(text))) => match Message::decode(&text) {
                    Ok(m) => match classify_reply(&m, &[token]) {
                        Reply::Busy { code, by } => break End::Busy(describe_busy(&code, &by)),
                        _ if m.kind == "diag" => tracing::debug!(
                            "board diag: firmware {}",
                            m.data
                                .get("firmware")
                                .and_then(|v| v.as_str())
                                .map(|s| printable(&crate::text::scrub(s, &[token]), 32))
                                .unwrap_or_default()
                        ),
                        _ => {} // M0 ignores the rest (actions arrive in M1)
                    },
                    Err(e) => tracing::warn!("bad message from board: {e}"),
                },
                Some(Ok(_)) => {} // ping/pong are answered by tungstenite; binary isn't expected
                }
            }
        }
    };
    drop(rx);
    feeds_task.abort();
    let _ = tokio::time::timeout(Duration::from_secs(2), SinkExt::close(&mut ws)).await;
    SessionResult {
        end,
        signed_in_for: Some(started.elapsed()),
        welcome: Some(welcome),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{DuplexStream, duplex};
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::protocol::Role;

    type Mem = WebSocketStream<DuplexStream>;

    async fn pair(buffer: usize) -> (Mem, Mem) {
        let (a, b) = duplex(buffer);
        (
            WebSocketStream::from_raw_socket(a, Role::Client, None).await,
            WebSocketStream::from_raw_socket(b, Role::Server, None).await,
        )
    }

    fn hello_msg() -> Message {
        Message::new("hello", json!({}).as_object().unwrap().clone())
    }

    fn welcome_frame() -> Ws {
        Ws::text(Message::new("welcome", json!({}).as_object().unwrap().clone()).encode())
    }

    /// A session whose feeds never send anything and never end.
    async fn idle_session(ws: Mem) -> SessionResult {
        run_with(ws, hello_msg(), "tok-en-value", |tx| {
            tokio::spawn(async move {
                let _tx = tx;
                std::future::pending::<()>().await;
            })
        })
        .await
    }

    #[tokio::test(start_paused = true)]
    async fn a_board_that_never_answers_pings_is_lost_after_40_s() {
        let (client, mut server) = pair(64 * 1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            server.send(welcome_frame()).await.unwrap();
            // Holds the connection open but never reads again, so never answers a ping.
            std::future::pending::<()>().await;
        });
        let t0 = Instant::now();
        let result = idle_session(client).await;
        board.abort();
        assert_eq!(
            result.end,
            End::Lost("no answer from the board for 40 s".into())
        );
        assert_eq!(Instant::now() - t0, SILENCE_LIMIT);
        assert!(result.welcome.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_board_that_answers_pings_keeps_the_session_alive() {
        let (client, mut server) = pair(64 * 1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            server.send(welcome_frame()).await.unwrap();
            // Reading answers each ping with a pong. After 100 s the board closes.
            let _ = tokio::time::timeout(Duration::from_secs(100), async {
                while server.next().await.is_some() {}
            })
            .await;
            let _ = server.close(None).await;
        });
        let t0 = Instant::now();
        let result = idle_session(client).await;
        board.abort();
        assert_eq!(result.end, End::Closed);
        assert!(Instant::now() - t0 >= Duration::from_secs(100));
    }

    #[tokio::test(start_paused = true)]
    async fn a_send_that_never_completes_is_lost_after_10_s() {
        let (client, mut server) = pair(1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            server.send(welcome_frame()).await.unwrap();
            std::future::pending::<()>().await; // never reads: the 1 KB pipe fills up
        });
        let (tx_out, mut rx_out) = mpsc::channel::<mpsc::Sender<Message>>(1);
        let session = tokio::spawn(run_with(client, hello_msg(), "tok-en-value", move |tx| {
            let big = Message::new(
                "stats",
                json!({"blob": "z".repeat(64 * 1024)})
                    .as_object()
                    .unwrap()
                    .clone(),
            );
            tokio::spawn(async move {
                let _ = tx.send(big).await;
                let _ = tx_out.send(tx).await; // keeps the sender alive
                std::future::pending::<()>().await;
            })
        }));
        let t0 = Instant::now();
        let result = session.await.unwrap();
        board.abort();
        let _keep = rx_out.try_recv();
        let End::Lost(why) = result.end else {
            panic!("expected Lost, got {:?}", result.end)
        };
        assert!(why.contains("stopped accepting data for 10 s"), "{why}");
        // the 10 s deadline, then at most the 2 s the polite close may take on a stuck pipe
        let took = Instant::now() - t0;
        assert!(
            took >= SEND_TIMEOUT && took <= SEND_TIMEOUT + Duration::from_secs(2),
            "{took:?}"
        );
    }
}
