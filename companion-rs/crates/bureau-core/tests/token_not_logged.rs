//! `RUST_LOG=trace` must not print the token: tungstenite traces whole frames, and `hello`
//! carries it. One real tungstenite client/server pair over in-memory streams; the control run
//! (without the caps) proves the traces really contain the frame, so the check isn't vacuous.
//! The same for the HTTPS client (reqwest, hyper) and the token header.
//! One test only: the `log` -> `tracing` bridge is process-global.

use std::io;
use std::sync::{Arc, Mutex};

use bureau_core::credentials::Credentials;
use bureau_core::link::BoardLink;
use bureau_core::logging::subscriber;
use bureau_core::protocol::{Hello, hello};
use bureau_core::secrets::Token;
use bureau_core::testing::{fixture_cert, tls_server};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message as Ws;
use tracing_subscriber::EnvFilter;

const TOKEN: &str = "t0k3n-value-never-logged";

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl io::Write for Buf {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

async fn send_hello_through_a_real_pair() {
    let (a, b) = tokio::io::duplex(65536);
    let server = tokio::spawn(async move {
        let mut ws = tokio_tungstenite::accept_async(b).await.unwrap();
        let first = ws.next().await.unwrap().unwrap();
        assert!(first.into_text().unwrap().contains(TOKEN));
        let _ = ws.close(None).await;
    });
    let (mut ws, _) = tokio_tungstenite::client_async("ws://board.invalid/ws", a)
        .await
        .unwrap();
    let h = Hello {
        token: TOKEN,
        version: "0.3.0",
        os: "windows",
        computer: "PC",
        capabilities: &[],
        yield_: false,
    };
    ws.send(Ws::text(hello(&h).encode())).await.unwrap();
    let _ = ws.next().await;
    server.await.unwrap();
}

async fn get_through_a_real_board() {
    let server = tls_server("test", |mut conn| async move {
        let mut buf = [0u8; 4096];
        let mut head = Vec::new();
        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = conn.read(&mut buf).await.unwrap();
            head.extend_from_slice(&buf[..n]);
        }
        conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
        conn.flush().await.unwrap();
    })
    .await;
    let creds = Credentials {
        token: Token::new(TOKEN),
        pin: fixture_cert("test"),
    };
    let reply = BoardLink::with_credentials("127.0.0.1", server.port, creds)
        .http()
        .await
        .unwrap()
        .get("/update/status", &[], std::time::Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(reply.status, 200);
}

async fn captured_http(sub: impl tracing::Subscriber + Send + Sync + 'static, buf: &Buf) -> String {
    let _guard = tracing::subscriber::set_default(sub);
    get_through_a_real_board().await;
    drop(_guard);
    String::from_utf8_lossy(&buf.0.lock().unwrap()).into_owned()
}

async fn captured(sub: impl tracing::Subscriber + Send + Sync + 'static, buf: &Buf) -> String {
    let _guard = tracing::subscriber::set_default(sub);
    send_hello_through_a_real_pair().await;
    drop(_guard);
    String::from_utf8_lossy(&buf.0.lock().unwrap()).into_owned()
}

#[tokio::test(flavor = "current_thread")]
async fn trace_level_logging_never_shows_the_token() {
    tracing_log::LogTracer::init().unwrap();

    let buf = Buf::default();
    let w = buf.clone();
    let uncapped = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new("trace"))
        .with_ansi(false)
        .with_writer(move || w.clone())
        .finish();
    let uncapped = captured(uncapped, &buf).await;
    assert!(
        uncapped.contains(TOKEN),
        "control: uncapped traces should show the frame, or this test proves nothing:
{uncapped}"
    );

    for env in [
        "trace",
        "tungstenite=trace",
        "tungstenite::protocol=trace",
        "tokio_tungstenite::compat=trace",
    ] {
        let buf = Buf::default();
        let w = buf.clone();
        let capped = captured(subscriber(Some(env), move || w.clone()), &buf).await;
        assert!(
            !capped.contains(TOKEN),
            "RUST_LOG={env}: token in the logs:
{capped}"
        );
    }

    // The HTTPS client: the control proves the run really logs at trace level (hyper's events
    // are there); with the caps, nothing of it more verbose than INFO is, token or not.
    let buf = Buf::default();
    let w = buf.clone();
    let uncapped = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new("trace"))
        .with_ansi(false)
        .with_writer(move || w.clone())
        .finish();
    let uncapped = captured_http(uncapped, &buf).await;
    assert!(
        uncapped.contains("hyper"),
        "control: uncapped traces should show hyper's events:
{uncapped}"
    );
    for env in [
        "trace",
        "hyper=trace",
        "hyper_util=trace",
        "hyper_util::client::legacy::connect=trace",
        "reqwest=trace",
    ] {
        let buf = Buf::default();
        let w = buf.clone();
        let capped = captured_http(subscriber(Some(env), move || w.clone()), &buf).await;
        assert!(
            !capped.contains(TOKEN) && !capped.to_ascii_lowercase().contains("x-bureau-token"),
            "RUST_LOG={env}: token header in the logs:
{capped}"
        );
        assert!(
            !capped.contains("hyper") && !capped.contains("reqwest"),
            "RUST_LOG={env}: the HTTP client logs above INFO:
{capped}"
        );
    }
}
