//! One connection's life after the link is up: hello, welcome, then feeds out and board messages in.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::Message as Ws;

use crate::feed::{FeedSet, Outgoing, log_troubles};
use crate::protocol::{MAX_TEXT_FRAME, Message, Reply, Welcome, classify_reply, screen_change};

/// A WebSocket ping every 20 s, and the board is lost when nothing at all (a pong included) has
/// arrived for 40 s: Python websockets' ping_interval and ping_timeout (20 and 20).
pub const PING_EVERY: Duration = Duration::from_secs(20);
pub const SILENCE_LIMIT: Duration = Duration::from_secs(40);
/// A small frame must be accepted by the connection within this, or the board is lost. 20 s,
/// like Python websockets' ping timeout: at -75 dBm the board's Wi-Fi stalled a small frame for
/// 10 s and then carried on, and a 10 s limit dropped the connection for it.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(20);
/// A big frame gets one more second for every this many bytes. Over the board's weak Wi-Fi
/// (-71 dBm) a 248 KB album cover took longer than 10 s while still moving, and a fixed limit
/// dropped the connection on every cover (Python's websockets has no send deadline at all).
pub const SLOW_LINK_BYTES_PER_S: usize = 8 * 1024;
/// When a session ends, how long its feeds have to see it and finish (each feed's `end()`)
/// before their task is aborted. A feed still mid-read then is aborted without `end()`.
pub const FEEDS_END_GRACE: Duration = Duration::from_secs(1);

/// How long a frame of `len` bytes may take to be accepted before the board counts as lost.
pub fn send_timeout(len: usize) -> Duration {
    SEND_TIMEOUT + Duration::from_secs((len / SLOW_LINK_BYTES_PER_S) as u64)
}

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

use crate::link::{LinkError, answer_to_hello, describe_busy};

/// How long `why_lost` reads on: what it looks for has already come.
const LAST_WORDS: Duration = Duration::from_secs(1);

async fn send<S>(ws: &mut S, frame: Ws) -> Result<(), String>
where
    S: Sink<Ws, Error = WsError> + Unpin,
{
    let limit = send_timeout(frame.len());
    match tokio::time::timeout(limit, ws.send(frame)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err(format!(
            "the board stopped accepting data for {} s",
            limit.as_secs()
        )),
    }
}

/// `send`, with the time it took not counted as silence from the board. Nothing is read while a
/// frame is being sent, and a big one (a 248 KB cover on weak Wi-Fi) can take tens of seconds, so
/// `last_heard` is moved on by however long the send took. Only that long, not to "now": a ping
/// goes into the socket's buffer at once even when the board is hung, so a finished send proves
/// nothing by itself, while one that took long was being taken in by the board.
async fn send_unheard<S>(ws: &mut S, frame: Ws, last_heard: &mut Instant) -> Result<(), String>
where
    S: Sink<Ws, Error = WsError> + Unpin,
{
    let began = Instant::now();
    send(ws, frame).await?;
    *last_heard += began.elapsed();
    Ok(())
}

/// How a session ended whose sending failed with `why`. The board may have said it first: a
/// `replaced` that came while a big frame went out is still unread, and taking that for a lost
/// connection would have this companion take the board straight back from the new one.
async fn why_lost<S>(ws: &mut S, token: &str, why: String) -> End
where
    S: Stream<Item = Result<Ws, WsError>> + Unpin,
{
    let said = async {
        while let Some(Ok(frame)) = ws.next().await {
            if let Ws::Text(text) = frame
                && let Ok(m) = Message::decode(&text)
                && let Reply::Busy { code, by, .. } = classify_reply(&m, &[token])
            {
                return Some(End::Busy(describe_busy(&code, &by)));
            }
        }
        None
    };
    let said = tokio::time::timeout(LAST_WORDS, said).await;
    said.ok().flatten().unwrap_or(End::Lost(why))
}

/// What the companion does with the messages the board sends after `welcome` (everything
/// except the `busy`/`replaced` errors, which end the session, and `screen` and `forgot`, which are for the
/// feeds): `diag`, `action`.
/// `handle` must not block: do the work on another task and put any answer into `out`.
pub trait BoardHandler: Send + Sync + 'static {
    fn handle(&self, msg: Message, out: mpsc::Sender<Outgoing>);
}

/// A handler that ignores everything (the probe, tests).
pub struct IgnoreBoard;
impl BoardHandler for IgnoreBoard {
    fn handle(&self, _msg: Message, _out: mpsc::Sender<Outgoing>) {}
}

/// What a session needs besides the feeds.
pub struct Extras {
    /// Sent right after `welcome` (PROTOCOL.md `config`).
    pub config: Option<Message>,
    pub handler: Arc<dyn BoardHandler>,
    /// The budget for "bad message from board" lines. Made once by the caller and kept across
    /// sessions, so a board that reconnects after each burst does not get a fresh allowance.
    pub bad_messages: Arc<crate::throttle::WarnBudget>,
    /// Where the session and its feeds are noted for the settings window: the running
    /// companion's, kept across sessions.
    pub telemetry: Arc<crate::telemetry::Telemetry>,
    /// Told the board's welcome as soon as the session is signed in (the runtime's status).
    pub on_welcome: Option<OnWelcome>,
    /// Whether the board's screen is lit, as this session last heard (`welcome`, `screen`). The
    /// feeds follow it.
    screen: watch::Sender<bool>,
    /// Counts the board's `forgot` messages; the feeds send everything again for each.
    forgot: watch::Sender<u32>,
}

/// What `Extras::on_welcome` holds.
pub type OnWelcome = Arc<dyn Fn(&Welcome) + Send + Sync>;

impl Extras {
    /// With a budget of its own; pass one made earlier with `with_bad_messages` to share it.
    pub fn new(config: Option<Message>, handler: Arc<dyn BoardHandler>) -> Self {
        Self {
            config,
            handler,
            bad_messages: Arc::default(),
            telemetry: Arc::default(),
            on_welcome: None,
            screen: watch::Sender::new(true),
            forgot: watch::Sender::new(0),
        }
    }

    pub fn on_welcome(mut self, f: impl Fn(&Welcome) + Send + Sync + 'static) -> Self {
        self.on_welcome = Some(Arc::new(f));
        self
    }

    pub fn with_telemetry(mut self, telemetry: Arc<crate::telemetry::Telemetry>) -> Self {
        self.telemetry = telemetry;
        self
    }

    pub fn with_bad_messages(mut self, budget: Arc<crate::throttle::WarnBudget>) -> Self {
        self.bad_messages = budget;
        self
    }
}

/// The text of `m`, unless it is over the board's frame limit: the board drops the connection
/// on a text frame over its limit, and would again at every reconnect, so it is refused here.
fn within_frame_limit(m: &Message) -> Option<String> {
    let text = m.encode();
    if text.len() > MAX_TEXT_FRAME {
        tracing::warn!(
            "not sending a {} message of {} bytes: over the board's {} byte limit",
            crate::text::printable(&m.kind, 32),
            text.len(),
            MAX_TEXT_FRAME
        );
        return None;
    }
    Some(text)
}

pub async fn run<S>(
    ws: S,
    hello: Message,
    token: &str,
    feeds: FeedSet,
    extras: Extras,
) -> SessionResult
where
    S: Stream<Item = Result<Ws, WsError>> + Sink<Ws, Error = WsError> + Unpin,
{
    let feeds = feeds
        .noting_to(extras.telemetry.clone())
        .watching(extras.screen.clone())
        .forgetting(extras.forgot.clone());
    run_with(ws, hello, token, extras, move |welcome, tx| {
        tokio::spawn(feeds.run(welcome, tx, log_troubles()))
    })
    .await
}

/// Aborts a task when dropped.
struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// `run`, with whatever produces the outgoing messages (`start`, given the welcome and the
/// channel's sender) left to the caller, so tests can drive the connection without feeds.
async fn run_with<S>(
    mut ws: S,
    hello: Message,
    token: &str,
    extras: Extras,
    start: impl FnOnce(Welcome, mpsc::Sender<Outgoing>) -> JoinHandle<()>,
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
    let welcome = match answer_to_hello(&mut ws, token).await {
        Ok(w) => w,
        Err(e) => {
            return not_signed_in(match e {
                LinkError::Busy { .. } => End::Busy(e.to_string()),
                LinkError::Refused(code) => End::Refused(code),
                other => End::Lost(other.to_string()),
            });
        }
    };
    tracing::info!(
        "connected to board (firmware {})",
        welcome.firmware.as_deref().unwrap_or("?")
    );
    extras.screen.send_replace(welcome.screen_on);
    let started = Instant::now();
    // For the settings window's Status page: signed in from here until this function ends,
    // however it ends (an aborted task or a dropped runtime included).
    let _signed_in = crate::telemetry::SessionGuard::start(
        extras.telemetry.clone(),
        welcome.firmware.as_deref(),
    );
    if let Some(told) = &extras.on_welcome {
        told(&welcome);
    }
    if let Some(config) = &extras.config
        && let Some(text) = within_frame_limit(config)
        && let Err(e) = send(&mut ws, Ws::text(text)).await
    {
        return SessionResult {
            end: End::Lost(e),
            signed_in_for: Some(started.elapsed()),
            welcome: Some(welcome),
        };
    }
    let (tx, mut rx) = mpsc::channel::<Outgoing>(32);
    let feeds_task = start(welcome.clone(), tx.clone());
    // Ends the feeds when this session is dropped part-way (aborted by the runtime on cancel),
    // not only on the normal path below: no feed keeps reading after its session is gone.
    let _feeds_guard = AbortOnDrop(feeds_task.abort_handle());
    let mut ping = tokio::time::interval_at(started + PING_EVERY, PING_EVERY);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_heard = started;
    let bad_messages = extras.bad_messages.clone();
    let mut feeds_task = feeds_task;
    let mut feeds_done = false;
    let end = loop {
        // Biased: whatever the board sent while a frame was going out is read before the
        // silence limit is looked at.
        tokio::select! {
            biased;
            // The session holds its own sender, so a feeds task that died would otherwise go
            // unnoticed: the board would just stop receiving.
            _ = &mut feeds_task => {
                feeds_done = true;
                break End::Lost("feeds stopped".into());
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
                            Reply::Busy { code, by, .. } => break End::Busy(describe_busy(&code, &by)),
                            _ if m.kind == "screen" => {
                                if let Some(on) = screen_change(&m) {
                                    tracing::debug!("the board's screen is {}", if on { "on" } else { "dark" });
                                    extras.screen.send_replace(on);
                                }
                            }
                            _ if m.kind == "forgot" => {
                                tracing::debug!("the board forgot what it was sent: sending it all again");
                                extras.forgot.send_modify(|n| *n = n.wrapping_add(1));
                            }
                            _ => extras.handler.handle(m, tx.clone()),
                        },
                        Err(e) => bad_messages.warn(format_args!("bad message from board: {e}")),
                    },
                    Some(Ok(_)) => {} // ping/pong are answered by tungstenite; binary isn't expected
                }
            }
            out = rx.recv() => {
                let Some(out) = out else { break End::Closed };
                let frame = match out {
                    Outgoing::Json(m) => {
                        let Some(text) = within_frame_limit(&m) else { continue };
                        Ws::text(text)
                    }
                    Outgoing::Binary(b) => Ws::binary(b),
                };
                if let Err(e) = send_unheard(&mut ws, frame, &mut last_heard).await {
                    break why_lost(&mut ws, token, e).await;
                }
            }
            _ = ping.tick() => {
                if let Err(e) = send_unheard(&mut ws, Ws::Ping(Default::default()), &mut last_heard).await {
                    break why_lost(&mut ws, token, e).await;
                }
            }
            () = tokio::time::sleep_until(last_heard + SILENCE_LIMIT) => {
                break End::Lost(format!("no answer from the board for {} s", SILENCE_LIMIT.as_secs()));
            }
        }
    };
    drop(rx);
    drop(tx);
    // The feeds see the channel close and end themselves (each feed's `end()`), unless one is
    // in the middle of a read: they get a moment, then are aborted.
    if !feeds_done
        && tokio::time::timeout(FEEDS_END_GRACE, &mut feeds_task)
            .await
            .is_err()
    {
        feeds_task.abort();
    }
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

    fn extras() -> Extras {
        Extras::new(None, Arc::new(IgnoreBoard))
    }

    async fn idle_session(ws: Mem) -> SessionResult {
        run_with(ws, hello_msg(), "tok-en-value", extras(), |_welcome, tx| {
            tokio::spawn(async move {
                tx.closed().await;
            })
        })
        .await
    }

    #[tokio::test(start_paused = true)]
    async fn feeds_that_stop_end_the_session() {
        let (client, mut server) = pair(64 * 1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            server.send(welcome_frame()).await.unwrap();
            while server.next().await.is_some() {}
        });
        let result = run_with(client, hello_msg(), "tok-en-value", extras(), |_w, _tx| {
            tokio::spawn(async {})
        })
        .await;
        board.abort();
        assert_eq!(result.end, End::Lost("feeds stopped".into()));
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

    /// A connection whose sending side takes `delay` to finish any frame over `big` bytes, as a
    /// cover does over the board's weak Wi-Fi. Reading is untouched.
    struct SlowSend {
        inner: Mem,
        big: usize,
        delay: Duration,
        waiting: Option<std::pin::Pin<Box<tokio::time::Sleep>>>,
        /// The connection is gone by the time the frame is out.
        breaks: bool,
    }

    impl Stream for SlowSend {
        type Item = Result<Ws, WsError>;
        fn poll_next(
            self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            std::pin::Pin::new(&mut self.get_mut().inner).poll_next(cx)
        }
    }

    impl Sink<Ws> for SlowSend {
        type Error = WsError;
        fn poll_ready(
            self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), WsError>> {
            std::pin::Pin::new(&mut self.get_mut().inner).poll_ready(cx)
        }
        fn start_send(self: std::pin::Pin<&mut Self>, item: Ws) -> Result<(), WsError> {
            let me = self.get_mut();
            if item.len() > me.big {
                me.waiting = Some(Box::pin(tokio::time::sleep(me.delay)));
            }
            std::pin::Pin::new(&mut me.inner).start_send(item)
        }
        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), WsError>> {
            let me = self.get_mut();
            if let Some(wait) = me.waiting.as_mut() {
                std::task::ready!(std::future::Future::poll(wait.as_mut(), cx));
                me.waiting = None;
                if me.breaks {
                    return std::task::Poll::Ready(Err(WsError::ConnectionClosed));
                }
            }
            std::pin::Pin::new(&mut me.inner).poll_flush(cx)
        }
        fn poll_close(
            self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), WsError>> {
            std::pin::Pin::new(&mut self.get_mut().inner).poll_close(cx)
        }
    }

    /// Nothing is read while a cover goes out; the 45 s it takes are not 45 s of silence from a
    /// board that answers every ping.
    #[tokio::test(start_paused = true)]
    async fn a_slow_big_send_does_not_count_as_silence() {
        let (client, mut server) = pair(64 * 1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            server.send(welcome_frame()).await.unwrap();
            // Reading answers each ping; after 150 s the board closes.
            let _ = tokio::time::timeout(Duration::from_secs(150), async {
                while server.next().await.is_some() {}
            })
            .await;
            let _ = server.close(None).await;
        });
        let slow = SlowSend {
            inner: client,
            big: 64 * 1024,
            delay: Duration::from_secs(45),
            waiting: None,
            breaks: false,
        };
        let cover = 248 * 1024;
        assert!(send_timeout(cover) > Duration::from_secs(45));
        let t0 = Instant::now();
        let result = run_with(
            slow,
            hello_msg(),
            "tok-en-value",
            extras(),
            move |_w, tx| {
                tokio::spawn(async move {
                    // At 30 s, 10 s after the last pong: the send ends at 75 s, past 20 + 40.
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    tx.send(Outgoing::Binary(vec![7u8; cover])).await.unwrap();
                    tx.closed().await;
                })
            },
        )
        .await;
        board.abort();
        assert_eq!(result.end, End::Closed);
        assert!(Instant::now() - t0 >= Duration::from_secs(150));
    }

    /// Another companion takes the board while a cover goes out: the send fails, but what the
    /// board said before it hung up is why the session ended, so this one waits its turn.
    #[tokio::test(start_paused = true)]
    async fn replaced_in_the_middle_of_a_send_is_busy_not_lost() {
        for said in [true, false] {
            let (client, mut server) = pair(64 * 1024).await;
            let board = tokio::spawn(async move {
                let _hello = server.next().await;
                server.send(welcome_frame()).await.unwrap();
                tokio::time::sleep(Duration::from_secs(10)).await;
                if said {
                    let data = json!({"code": "replaced", "by": "laptop"});
                    let why = Message::new("error", data.as_object().unwrap().clone());
                    server.send(Ws::text(why.encode())).await.unwrap();
                }
                while server.next().await.is_some() {}
            });
            let breaking = SlowSend {
                inner: client,
                big: 64 * 1024,
                delay: Duration::from_secs(20),
                waiting: None,
                breaks: true,
            };
            let feeds = move |_w: Welcome, tx: mpsc::Sender<Outgoing>| {
                tokio::spawn(async move {
                    let cover = vec![7u8; 100 * 1024];
                    tx.send(Outgoing::Binary(cover)).await.unwrap();
                    tx.closed().await;
                })
            };
            let end = run_with(breaking, hello_msg(), "tok-en-value", extras(), feeds)
                .await
                .end;
            board.abort();
            match end {
                End::Busy(who) => assert!(said && who.contains("laptop"), "{who}"),
                End::Lost(_) => assert!(!said),
                other => panic!("{other:?}"),
            }
        }
    }

    /// When the session ends its feeds are told (each feed's `end()`), not just aborted.
    #[tokio::test(start_paused = true)]
    async fn the_feeds_are_ended_when_the_session_ends() {
        use crate::feed::{Feed, FeedSet, Payload, Policy, spec};
        use std::sync::atomic::{AtomicU32, Ordering};
        struct Quiet(Arc<AtomicU32>);
        impl Feed for Quiet {
            fn name(&self) -> &'static str {
                "quiet"
            }
            fn policy(&self) -> Policy {
                Policy::new(Duration::from_secs(60))
            }
            fn capabilities(&self) -> Vec<&'static str> {
                Vec::new()
            }
            fn read(&mut self) -> Result<Option<Payload>, String> {
                Ok(None)
            }
            fn end(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let ended = Arc::new(AtomicU32::new(0));
        let made = ended.clone();
        let feeds = FeedSet::new(vec![spec(move || Box::new(Quiet(made.clone())))]);
        let (client, mut server) = pair(64 * 1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            server.send(welcome_frame()).await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
            let _ = server.close(None).await;
            while server.next().await.is_some() {}
        });
        let result = run(client, hello_msg(), "tok-en-value", feeds, extras()).await;
        board.abort();
        assert_eq!(result.end, End::Closed);
        assert_eq!(ended.load(Ordering::SeqCst), 1, "end() ran once");
    }

    /// The board's `forgot` (and nothing else of the kind): every feed sends its message again,
    /// unchanged, and the handler never hears of it.
    #[tokio::test(start_paused = true)]
    async fn forgot_makes_the_feeds_send_again_and_is_not_the_handlers() {
        use crate::feed::{Feed, FeedSet, Payload, Policy, spec};
        struct Same;
        impl Feed for Same {
            fn name(&self) -> &'static str {
                "same"
            }
            fn policy(&self) -> Policy {
                Policy::new(Duration::from_secs(1000)) // never of itself, and not `always`
            }
            fn capabilities(&self) -> Vec<&'static str> {
                Vec::new()
            }
            fn read(&mut self) -> Result<Option<Payload>, String> {
                Ok(json!({"n": 1}).as_object().cloned())
            }
        }
        struct Nothing;
        impl BoardHandler for Nothing {
            fn handle(&self, m: Message, _out: mpsc::Sender<Outgoing>) {
                panic!("{} is the session's own", m.kind);
            }
        }
        let (client, mut server) = pair(64 * 1024).await;
        let board = tokio::spawn(async move {
            let frame = |kind: &str| Ws::text(Message::new(kind, Default::default()).encode());
            let _hello = server.next().await;
            server.send(frame("welcome")).await.unwrap();
            let mut said = vec![];
            for _ in 0..3 {
                let Some(Ok(Ws::Text(t))) = server.next().await else {
                    panic!("a message")
                };
                said.push(Message::decode(&t).unwrap().kind);
                server.send(frame("forgot")).await.unwrap();
            }
            let _ = server.close(None).await;
            said
        });
        let feeds = FeedSet::new(vec![spec(|| Box::new(Same))]);
        let result = run(
            client,
            hello_msg(),
            "tok-en-value",
            feeds,
            Extras::new(None, Arc::new(Nothing)),
        )
        .await;
        assert_eq!(result.end, End::Closed);
        assert_eq!(board.await.unwrap(), ["same", "same", "same"]);
    }

    /// What each feed is told of the screen: `welcome`'s word, then each `screen`.
    #[tokio::test(start_paused = true)]
    async fn the_feeds_are_told_whether_the_boards_screen_is_on() {
        use crate::feed::{Feed, FeedSet, Payload, Policy, spec};
        struct Eyes(bool);
        impl Feed for Eyes {
            fn name(&self) -> &'static str {
                "eyes"
            }
            fn policy(&self) -> Policy {
                Policy {
                    dark: Some(Duration::from_secs(1)),
                    ..Policy::new(Duration::from_secs(1))
                }
            }
            fn capabilities(&self) -> Vec<&'static str> {
                Vec::new()
            }
            fn screen(&mut self, on: bool) {
                self.0 = on;
            }
            fn read(&mut self) -> Result<Option<Payload>, String> {
                Ok(json!({"lit": self.0}).as_object().cloned())
            }
        }
        struct Nothing;
        impl BoardHandler for Nothing {
            fn handle(&self, m: Message, _out: mpsc::Sender<Outgoing>) {
                panic!("{} is the session's own", m.kind);
            }
        }
        for (welcome, first) in [
            (json!({"screen": {"w": 800, "h": 480, "on": false}}), false),
            (json!({}), true), // older firmware
        ] {
            let (client, mut server) = pair(64 * 1024).await;
            let board = tokio::spawn(async move {
                let frame = |kind: &str, data: serde_json::Value| {
                    Ws::text(Message::new(kind, data.as_object().unwrap().clone()).encode())
                };
                let _hello = server.next().await;
                server.send(frame("welcome", welcome)).await.unwrap();
                let mut said = vec![];
                for next in [
                    json!({"on": !first}),
                    json!({"on": 1}),
                    json!({"on": first}),
                ] {
                    // Sent only when it changes, so each is one change the feed was told of.
                    if next != json!({"on": 1}) {
                        let Some(Ok(Ws::Text(t))) = server.next().await else {
                            panic!("a message")
                        };
                        said.push(Message::decode(&t).unwrap().data["lit"].clone());
                    }
                    server.send(frame("screen", next)).await.unwrap();
                }
                let Some(Ok(Ws::Text(t))) = server.next().await else {
                    panic!("a message")
                };
                said.push(Message::decode(&t).unwrap().data["lit"].clone());
                let _ = server.close(None).await;
                said
            });
            let feeds = FeedSet::new(vec![spec(|| Box::new(Eyes(true)))]);
            let extras = Extras::new(None, Arc::new(Nothing));
            let result = run(client, hello_msg(), "tok-en-value", feeds, extras).await;
            assert_eq!(result.end, End::Closed);
            assert_eq!(board.await.unwrap(), [first, !first, first]);
        }
    }

    #[test]
    fn a_big_frame_gets_longer_than_a_small_one() {
        // A small frame: 20 s. A full-size cover (248 KB) over a weak link moves slowly but
        // steadily; it gets 20 s plus 1 s per 8 KB.
        assert_eq!(send_timeout(0), SEND_TIMEOUT);
        assert_eq!(send_timeout(500), SEND_TIMEOUT);
        assert_eq!(
            send_timeout(248 * 1024),
            SEND_TIMEOUT + Duration::from_secs(31)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_send_that_never_completes_is_lost_after_its_deadline() {
        let (client, mut server) = pair(1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            server.send(welcome_frame()).await.unwrap();
            std::future::pending::<()>().await; // never reads: the 1 KB pipe fills up
        });
        let (tx_out, mut rx_out) = mpsc::channel::<mpsc::Sender<Outgoing>>(1);
        let session = tokio::spawn(run_with(
            client,
            hello_msg(),
            "tok-en-value",
            extras(),
            move |_w, tx| {
                // Binary: a text frame this big is refused before it is sent.
                let big = vec![0u8; 64 * 1024];
                tokio::spawn(async move {
                    let _ = tx.send(Outgoing::Binary(big)).await;
                    let _ = tx_out.send(tx.clone()).await; // keeps the sender alive
                    tx.closed().await;
                })
            },
        ));
        let t0 = Instant::now();
        let result = session.await.unwrap();
        board.abort();
        let _keep = rx_out.try_recv();
        let End::Lost(why) = result.end else {
            panic!("expected Lost, got {:?}", result.end)
        };
        // 64 KB: 20 s + 8 s, then at most a last look for why, and the 2 s the polite close may
        // take on a stuck pipe
        let deadline = send_timeout(64 * 1024);
        assert!(why.contains("stopped accepting data for 28 s"), "{why}");
        let took = Instant::now() - t0;
        assert!(
            took >= deadline && took <= deadline + LAST_WORDS + Duration::from_secs(2),
            "{took:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn config_follows_welcome_and_binary_frames_go_out_as_binary() {
        let (client, mut server) = pair(64 * 1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            server.send(welcome_frame()).await.unwrap();
            let config = server.next().await.unwrap().unwrap();
            let frame = server.next().await.unwrap().unwrap();
            let _ = server.close(None).await;
            (config, frame)
        });
        let cfg = Message::new(
            "config",
            json!({"shortcuts": []}).as_object().unwrap().clone(),
        );
        let extras = Extras::new(Some(cfg), Arc::new(IgnoreBoard));
        let result = run_with(client, hello_msg(), "tok-en-value", extras, |_w, tx| {
            tokio::spawn(async move {
                tx.send(Outgoing::Binary(vec![1, 2, 3])).await.unwrap();
                tx.closed().await;
            })
        })
        .await;
        assert_eq!(result.end, End::Closed);
        let (config, frame) = board.await.unwrap();
        assert!(
            matches!(&config, Ws::Text(t) if t.contains("\"type\":\"config\"")),
            "{config:?}"
        );
        assert_eq!(frame, Ws::binary(vec![1u8, 2, 3]));
    }

    #[tokio::test(start_paused = true)]
    async fn a_text_frame_over_the_boards_limit_is_refused_and_the_next_one_goes() {
        let (client, mut server) = pair(256 * 1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            server.send(welcome_frame()).await.unwrap();
            let frame = server.next().await.unwrap().unwrap();
            let _ = server.close(None).await;
            frame
        });
        let result = run_with(client, hello_msg(), "tok-en-value", extras(), |_w, tx| {
            tokio::spawn(async move {
                let media = |title: String| {
                    Message::new(
                        "media",
                        json!({"title": title}).as_object().unwrap().clone(),
                    )
                };
                tx.send(Outgoing::Json(media("t".repeat(20 * 1024))))
                    .await
                    .unwrap();
                tx.send(Outgoing::Json(media("small".into())))
                    .await
                    .unwrap();
                tx.closed().await;
            })
        })
        .await;
        assert_eq!(result.end, End::Closed);
        let Ws::Text(t) = board.await.unwrap() else {
            panic!("a text frame")
        };
        assert!(
            t.contains("small") && t.len() <= MAX_TEXT_FRAME,
            "{}",
            t.len()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_welcome_reaches_the_feeds() {
        let (client, mut server) = pair(64 * 1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            let w = Message::new(
                "welcome",
                json!({"firmware": "9.9.9", "art_max": 352})
                    .as_object()
                    .unwrap()
                    .clone(),
            );
            server.send(Ws::text(w.encode())).await.unwrap();
            let _ = server.close(None).await;
        });
        let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
        let result = run_with(
            client,
            hello_msg(),
            "tok-en-value",
            extras(),
            move |w, tx| {
                let _ = seen_tx.send(w);
                tokio::spawn(async move {
                    tx.closed().await;
                })
            },
        )
        .await;
        board.await.unwrap();
        let w = seen_rx.await.unwrap();
        assert_eq!(
            (w.firmware.as_deref(), w.art_max),
            (Some("9.9.9"), Some(352))
        );
        assert_eq!(result.end, End::Closed);
    }

    /// The budget for bad-message lines is the caller's: a second session spends what the first
    /// one left, it does not start with a full allowance.
    #[tokio::test(start_paused = true)]
    async fn the_bad_message_budget_survives_a_second_session() {
        use crate::throttle::{Verdict, WarnBudget};
        let budget = Arc::new(WarnBudget::new(2, Duration::from_secs(3600)));
        for _ in 0..2 {
            let (client, mut server) = pair(64 * 1024).await;
            let board = tokio::spawn(async move {
                let _hello = server.next().await;
                server.send(welcome_frame()).await.unwrap();
                for _ in 0..2 {
                    server.send(Ws::text("not json")).await.unwrap();
                }
                let _ = server.close(None).await;
            });
            let extras = Extras::new(None, Arc::new(IgnoreBoard)).with_bad_messages(budget.clone());
            let result = run_with(client, hello_msg(), "tok-en-value", extras, |_w, tx| {
                tokio::spawn(async move {
                    tx.closed().await;
                })
            })
            .await;
            assert_eq!(result.end, End::Closed);
            board.await.unwrap();
        }
        // 4 bad frames over two sessions, 2 allowed: the window is still the first one, so
        // the next line is suppressed too.
        assert_eq!(budget.check(std::time::Instant::now()), Verdict::Suppress);
    }

    #[tokio::test(start_paused = true)]
    async fn a_message_from_the_board_reaches_the_handler_and_its_answer_goes_back() {
        struct Echo;
        impl BoardHandler for Echo {
            fn handle(&self, msg: Message, out: mpsc::Sender<Outgoing>) {
                if msg.kind == "action" {
                    let reply = Message::new(
                        "action_result",
                        json!({"ok": true}).as_object().unwrap().clone(),
                    );
                    let _ = out.try_send(Outgoing::Json(reply));
                }
            }
        }
        let (client, mut server) = pair(64 * 1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            server.send(welcome_frame()).await.unwrap();
            let action = Message::new(
                "action",
                json!({"kind": "media", "id": "next"})
                    .as_object()
                    .unwrap()
                    .clone(),
            );
            server.send(Ws::text(action.encode())).await.unwrap();
            let reply = server.next().await.unwrap().unwrap();
            let _ = server.close(None).await;
            reply
        });
        let extras = Extras::new(None, Arc::new(Echo));
        let result = run_with(client, hello_msg(), "tok-en-value", extras, |_w, tx| {
            tokio::spawn(async move {
                tx.closed().await;
            })
        })
        .await;
        assert_eq!(result.end, End::Closed);
        let reply = board.await.unwrap();
        assert!(
            matches!(&reply, Ws::Text(t) if t.contains("action_result")),
            "{reply:?}"
        );
    }
}
