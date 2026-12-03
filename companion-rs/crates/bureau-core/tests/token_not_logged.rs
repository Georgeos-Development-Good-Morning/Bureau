//! `RUST_LOG=trace` must not print the token: tungstenite traces whole frames, and `hello`
//! carries it. One real tungstenite client/server pair over in-memory streams; the control run
//! (without the caps) proves the traces really contain the frame, so the check isn't vacuous.
//! One test only: the `log` -> `tracing` bridge is process-global.

use std::io;
use std::sync::{Arc, Mutex};

use bureau_core::logging::subscriber;
use bureau_core::protocol::{Hello, hello};
use futures_util::{SinkExt, StreamExt};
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
}
