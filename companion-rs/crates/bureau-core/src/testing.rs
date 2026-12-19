//! Helpers for tests in several crates (feature `testing`).

use serde_json::{Number, Value};

mod fake_releases;
pub use fake_releases::{Asked, FakeReleases};

/// JSON with every number as f64, so `61` and `61.0` compare equal (Python writes
/// `61.0` for a float that is whole; the Rust side may write either). Object order never
/// matters to `Value`'s equality.
pub fn normalise(v: &Value) -> Value {
    match v {
        Value::Number(n) => {
            Number::from_f64(n.as_f64().unwrap_or(f64::NAN)).map_or(Value::Null, Value::Number)
        }
        Value::Array(a) => Value::Array(a.iter().map(normalise).collect()),
        Value::Object(o) => {
            Value::Object(o.iter().map(|(k, v)| (k.clone(), normalise(v))).collect())
        }
        other => other.clone(),
    }
}

#[track_caller]
pub fn assert_json_eq(got: &Value, want: &Value) {
    assert_eq!(
        normalise(got),
        normalise(want),
        "\n got: {got}\nwant: {want}"
    );
}

/// `protocol/fixtures`'s sibling for recorded Python outputs: `companion-rs/tests/golden`.
pub fn golden_dir() -> std::path::PathBuf {
    crate::manifest_dir!().join("../../tests/golden")
}

/// The crate's folder, found when the test executable runs somewhere else than where it was
/// built: a Windows exe cross-built in WSL carries a `/mnt/c/...` path that Windows cannot
/// open, but it is run from `companion-rs/target/win/`, which is next to `crates/<name>`.
/// `compiled` is `env!("CARGO_MANIFEST_DIR")` (use the `manifest_dir!` macro).
pub fn manifest_dir(compiled: &str) -> std::path::PathBuf {
    let built = std::path::PathBuf::from(compiled);
    if built.exists() {
        return built;
    }
    if let (Ok(exe), Some(name)) = (std::env::current_exe(), built.file_name()) {
        for dir in exe.ancestors() {
            let candidate = dir.join("crates").join(name);
            if candidate.join("Cargo.toml").exists() {
                return candidate;
            }
        }
    }
    built
}

/// The folder of the crate this is written in, as `manifest_dir` finds it.
#[macro_export]
macro_rules! manifest_dir {
    () => {
        $crate::testing::manifest_dir(env!("CARGO_MANIFEST_DIR"))
    };
}

// ---- a fake board's TLS side ---------------------------------------------------------------

use std::future::Future;
use std::sync::Arc;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivateSec1KeyDer};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;

/// A connection a fake board has accepted and handshaken.
pub type Conn = tokio_rustls::server::TlsStream<TcpStream>;

fn fixture_path(name: &str, kind: &str) -> std::path::PathBuf {
    crate::manifest_dir!()
        .join("../../../protocol/fixtures/tls")
        .join(format!("tls_{name}.{kind}.der"))
}

/// One of the two throwaway board identities in `protocol/fixtures/tls`: `"test"` or `"other"`.
pub fn fixture_cert(name: &str) -> CertificateDer<'static> {
    CertificateDer::from(std::fs::read(fixture_path(name, "crt")).unwrap())
}

fn fixture_key(name: &str) -> PrivateKeyDer<'static> {
    PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(
        std::fs::read(fixture_path(name, "key")).unwrap(),
    ))
}

/// A server with the board's TLS settings (TLS 1.2) and that identity.
pub fn acceptor(identity: &str) -> TlsAcceptor {
    let config = rustls::ServerConfig::builder_with_provider(crate::tls::provider())
        .with_protocol_versions(&[&rustls::version::TLS12])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![fixture_cert(identity)], fixture_key(identity))
        .unwrap();
    TlsAcceptor::from(Arc::new(config))
}

/// A fake board listening on loopback; every connection that completes the handshake goes to
/// `handler` on its own task. Stops when dropped.
pub struct TlsServer {
    pub port: u16,
    task: JoinHandle<()>,
}

impl Drop for TlsServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub async fn tls_server<F, Fut>(identity: &str, handler: F) -> TlsServer
where
    F: Fn(Conn) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let acceptor = acceptor(identity);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handler = Arc::new(handler);
    let task = tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let (acceptor, handler) = (acceptor.clone(), handler.clone());
            tokio::spawn(async move {
                if let Ok(conn) = acceptor.accept(tcp).await {
                    handler(conn).await;
                }
            });
        }
    });
    TlsServer { port, task }
}

/// One request a fake HTTPS board received. Header names are lower-case.
#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

async fn read_http(conn: &mut Conn) -> Option<(HttpRequest, Vec<u8>)> {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    let mut piece = [0u8; 8192];
    let end = loop {
        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        let n = conn.read(&mut piece).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&piece[..n]);
    };
    let head = String::from_utf8(buf[..end].to_vec()).ok()?;
    let mut lines = head.lines();
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let want: usize = headers
        .iter()
        .find(|(n, _)| n == "content-length")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[end + 4..].to_vec();
    while body.len() < want {
        let n = conn.read(&mut piece).await.ok()?;
        if n == 0 {
            return None;
        }
        body.extend_from_slice(&piece[..n]);
    }
    let raw = buf[..end + 4]
        .iter()
        .copied()
        .chain(body.iter().copied())
        .collect();
    Some((
        HttpRequest {
            method,
            path,
            headers,
            body,
        },
        raw,
    ))
}

/// A fake HTTPS board: one request per connection, answered by `handler` with (status, body).
pub async fn http_board<F>(identity: &str, handler: F) -> TlsServer
where
    F: Fn(HttpRequest) -> (u16, String) + Send + Sync + 'static,
{
    use tokio::io::AsyncWriteExt;
    let handler = Arc::new(handler);
    tls_server(identity, move |mut conn| {
        let handler = handler.clone();
        async move {
            let Some((request, _)) = read_http(&mut conn).await else {
                return;
            };
            let (status, body) = handler(request);
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = conn.write_all(reply.as_bytes()).await;
            let _ = conn.shutdown().await;
        }
    })
    .await
}

/// A connection with bytes already read from it put back in front.
pub struct Replay<S> {
    pre: Vec<u8>,
    pos: usize,
    inner: S,
}

impl<S: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for Replay<S> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.pos < self.pre.len() {
            let n = (self.pre.len() - self.pos).min(buf.remaining());
            let (start, end) = (self.pos, self.pos + n);
            buf.put_slice(&self.pre[start..end]);
            self.pos = end;
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for Replay<S> {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(cx, data)
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// A fake board with both of the real board's doors on one TLS port, as the firmware has them:
/// `GET /ws` upgrades to the WebSocket (answers `hello` with `welcome` naming the firmware held
/// in `firmware`), anything else is one HTTP request answered by `http`.
pub async fn dual_board<F>(
    identity: &str,
    http: F,
    firmware: Arc<std::sync::Mutex<String>>,
) -> TlsServer
where
    F: Fn(HttpRequest) -> (u16, String) + Send + Sync + 'static,
{
    let says = Arc::new(std::sync::Mutex::new(BoardSays {
        firmware,
        ..BoardSays::default()
    }));
    dual_board_saying(identity, http, says).await
}

/// What a fake board says at the moment of a `hello` (a test changes it as time goes by, to play
/// out an update): which firmware, on trial or not, or `busy`, or nothing (away).
#[derive(Clone, Default)]
pub struct BoardSays {
    pub firmware: Arc<std::sync::Mutex<String>>,
    /// The `trial` word of `welcome` and `busy`; `None` leaves it out (an older firmware).
    pub trial: Option<bool>,
    /// Answer `busy` instead of `welcome`, naming the firmware only when `names_firmware`.
    pub busy: bool,
    pub names_firmware: bool,
    /// The board is restarting or gone: the connection is dropped.
    pub away: bool,
}

/// `dual_board`, saying what `says` holds at each `hello`.
pub async fn dual_board_saying<F>(
    identity: &str,
    http: F,
    says: Arc<std::sync::Mutex<BoardSays>>,
) -> TlsServer
where
    F: Fn(HttpRequest) -> (u16, String) + Send + Sync + 'static,
{
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::AsyncWriteExt;
    use tokio_tungstenite::tungstenite::Message as Ws;
    let http = Arc::new(http);
    tls_server(identity, move |mut conn| {
        let (http, says) = (http.clone(), says.clone());
        async move {
            let Some((request, raw)) = read_http(&mut conn).await else {
                return;
            };
            if says.lock().unwrap().away {
                return;
            }
            if request.path == "/ws" {
                let Ok(mut ws) = tokio_tungstenite::accept_async(Replay {
                    pre: raw,
                    pos: 0,
                    inner: conn,
                })
                .await
                else {
                    return;
                };
                let Some(Ok(Ws::Text(_))) = ws.next().await else {
                    return;
                };
                let said = says.lock().unwrap().clone();
                let fw = said.firmware.lock().unwrap().clone();
                let mut data = serde_json::Map::new();
                if !said.busy || said.names_firmware {
                    data.insert("firmware".into(), fw.into());
                }
                if let Some(trial) = said.trial {
                    data.insert("trial".into(), trial.into());
                }
                let reply = if said.busy {
                    data.insert("code".into(), "busy".into());
                    serde_json::json!({"v": 1, "type": "error", "data": data})
                } else {
                    serde_json::json!({"v": 1, "type": "welcome", "data": data})
                };
                let _ = ws.send(Ws::text(reply.to_string())).await;
                let _ = ws.close(None).await;
                return;
            }
            let (status, body) = http(request);
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = conn.write_all(reply.as_bytes()).await;
            let _ = conn.shutdown().await;
        }
    })
    .await
}
