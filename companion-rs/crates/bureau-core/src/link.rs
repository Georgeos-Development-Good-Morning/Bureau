//! The Board link (GLOSSARY.md): the companion's one way of reaching the board. `BoardLink` is
//! made from the config folder and `[board]` (or `--host`/`--port`); before every connection it
//! reads the token and the pinned certificate again (`credentials::load`, through the secrets
//! module), then hands out a WebSocket (`connect`) or an HTTPS client (`http`). Every way that can
//! fail is one `LinkError`, whose `remedy` says what to do about it.
//!
//! A connection is TCP straight to the board (never a proxy), TLS with the pinned verifier alone
//! (ADR 0003: no plaintext fallback, no other trust), then the WebSocket handshake on /ws.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use rustls::pki_types::CertificateDer;

use crate::boardhttp::BoardHttp;
use crate::command;
use crate::config::BoardConfig;
use crate::credentials::{self, Credentials, LoadError};
use crate::keyring::CredentialStore;
use crate::protocol::{Hello, Message, Reply, Welcome, classify_reply, hello};
use crate::secrets::Secrets;
use crate::tls::{client_config, find_rustls_error, is_certificate_error, server_name};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_MESSAGE: usize = 64 * 1024;

pub type BoardSocket = WebSocketStream<TlsStream<TcpStream>>;

/// Everything that can go wrong reaching the board, from reading what was saved at pairing to
/// the board's answer. The text is for a person; `remedy` is for code that must act on it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    /// No board token is saved (or `$BUREAU_TOKEN` is empty).
    #[error("no board token: pair this computer with `{}`", command::run("pair"))]
    NotPaired,
    /// What was saved can't be used: paired without encryption, the certificate missing or not
    /// the one the token's record names, or a token with characters no board accepts.
    #[error("{0}")]
    PairAgain(String),
    #[error("couldn't read the OS keychain: {0}")]
    Keychain(String),
    /// The pinned verifier refused the board's certificate.
    #[error(
        "the board's certificate isn't the one saved when this computer was paired; pair again"
    )]
    Certificate,
    /// The board refused the token (`refused` and its code).
    #[error("refused: {0}")]
    Refused(String),
    /// Another companion has the board: `busy`, or `replaced` (it took over), and the computer
    /// the board names (may be empty).
    #[error("{}", describe_busy(code, by))]
    Busy {
        code: String,
        by: String,
        /// What the board says of its firmware: which, and whether it is on trial.
        firmware: Option<String>,
        trial: Option<bool>,
    },
    /// The connection was made but the sign-in went wrong (the board hung up, said something
    /// else than `welcome`, or nothing in time).
    #[error("{0}")]
    Lost(String),
    /// The board hung up during the sign-in.
    #[error("the board closed the connection")]
    Closed,
    #[error("the board didn't answer within {} s", CONNECT_TIMEOUT.as_secs())]
    Timeout,
    #[error("couldn't reach the board: {0}")]
    Unreachable(String),
    /// Connected, but the answer didn't come in time.
    #[error("the board didn't finish answering within {} s", .0.as_secs())]
    AnswerTimeout(Duration),
    #[error("the connection broke: {0}")]
    Broken(String),
    /// A request this side refused to send (a bad method, path or header).
    #[error("not sent: {0}")]
    BadRequest(&'static str),
    #[error("the board's answer wasn't usable HTTP: {0}")]
    BadReply(&'static str),
}

/// What to do about a `LinkError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remedy {
    /// Pair this computer (again): nothing will work until then.
    Pair,
    /// The board is busy with another companion: wait for it to stop.
    Wait,
    /// The board is off, away or slow: try again later.
    Retry,
    /// Fix the computer (its keychain), or report it: trying again won't change it.
    Fix,
}

impl LinkError {
    pub fn remedy(&self) -> Remedy {
        match self {
            LinkError::NotPaired
            | LinkError::PairAgain(_)
            | LinkError::Certificate
            | LinkError::Refused(_) => Remedy::Pair,
            LinkError::Busy { .. } => Remedy::Wait,
            LinkError::Lost(_)
            | LinkError::Closed
            | LinkError::Timeout
            | LinkError::Unreachable(_)
            | LinkError::AnswerTimeout(_)
            | LinkError::Broken(_)
            | LinkError::BadReply(_) => Remedy::Retry,
            LinkError::Keychain(_) | LinkError::BadRequest(_) => Remedy::Fix,
        }
    }

    /// Saved credentials that can't be used (as opposed to the board's answer).
    pub fn is_credentials(&self) -> bool {
        matches!(
            self,
            LinkError::NotPaired | LinkError::PairAgain(_) | LinkError::Keychain(_)
        )
    }
}

impl From<LoadError> for LinkError {
    fn from(e: LoadError) -> Self {
        match e {
            LoadError::NoToken => LinkError::NotPaired,
            LoadError::Keychain(why) => LinkError::Keychain(why),
            other @ (LoadError::Credential(_) | LoadError::Cert(_)) => {
                LinkError::PairAgain(other.to_string())
            }
        }
    }
}

/// "another companion (on PC) is using the board", from a `busy` or `replaced` error.
pub(crate) fn describe_busy(code: &str, by: &str) -> String {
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

/// How long the board may take to answer `hello`.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// A look closes politely, but waits no longer than this for the board's answer.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// This companion, as it names itself to the board: in a `hello` that only looks
/// (`BoardLink::look`) and in a `pair` (`pairing::request_token`). The programs make it once
/// (`computer_name`, the version, `os_name`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Who {
    pub computer: String,
    pub version: String,
    pub os: String,
}

/// Where the token and certificate are read from, before every connection.
type ReadCredentials = Arc<dyn Fn(&Path) -> Result<Credentials, LoadError> + Send + Sync>;

/// What to do with credentials the board has just accepted (`pairing::bind_legacy`).
type KeepCredentials = Arc<dyn Fn(&Path, &Credentials) + Send + Sync>;

/// The board this computer was paired with: where it is, and how its credentials are read.
#[derive(Clone)]
pub struct BoardLink {
    dir: PathBuf,
    host: String,
    port: u16,
    read: ReadCredentials,
    accepted: KeepCredentials,
}

impl std::fmt::Debug for BoardLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoardLink")
            .field("host", &self.host)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl BoardLink {
    /// The board of `[board]` (its name and encrypted port), with the credentials saved in `dir`
    /// and the OS keychain (or `$BUREAU_TOKEN`).
    pub fn new(dir: &Path, board: &BoardConfig) -> Self {
        Self {
            // Absolute now: the companion moves its working folder to the system folder before
            // it connects (`harden_process`), and a relative folder would then name another one.
            dir: std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf()),
            host: board.host.clone(),
            port: board.tls_port,
            read: Arc::new(credentials::load),
            accepted: Arc::new(|dir, creds| bind(dir, creds, &crate::secrets::system())),
        }
    }

    /// Another name or port than `[board]`'s, when given (`--host`, `--port`).
    pub fn at(mut self, host: Option<&str>, port: Option<u16>) -> Self {
        if let Some(h) = host {
            self.host = h.to_string();
        }
        if let Some(p) = port {
            self.port = p;
        }
        self
    }

    /// The credentials from these secrets instead of the system's (tests; nothing is read until
    /// a connection is made).
    pub fn with_secrets<S>(mut self, secrets: Secrets<S>) -> Self
    where
        S: CredentialStore + Send + Sync + 'static,
    {
        let secrets = Arc::new(secrets);
        let same = secrets.clone();
        self.read = Arc::new(move |dir| credentials::load_with(dir, &secrets));
        self.accepted = Arc::new(move |dir, creds| bind(dir, creds, &same));
        self
    }

    /// A link with the credentials already in hand (tests, and a check right after pairing).
    pub fn with_credentials(host: &str, port: u16, creds: Credentials) -> Self {
        Self {
            dir: PathBuf::new(),
            host: host.to_string(),
            port,
            read: Arc::new(move |_| Ok(creds.clone())),
            accepted: Arc::new(|_, _| {}),
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The WebSocket address, for a log line.
    pub fn url(&self) -> String {
        url(&self.host, self.port)
    }

    /// The token and pinned certificate, read now.
    pub fn credentials(&self) -> Result<Credentials, LinkError> {
        Ok((self.read)(&self.dir)?)
    }

    /// `credentials`, read on a blocking thread (a keychain read can block): for async code.
    pub async fn read_credentials(&self) -> Result<Credentials, LinkError> {
        let (read, dir) = (Arc::clone(&self.read), self.dir.clone());
        match tokio::task::spawn_blocking(move || read(&dir)).await {
            Ok(read) => Ok(read?),
            Err(_) => Err(LinkError::Keychain("the read was interrupted".into())),
        }
    }

    /// The board signed this computer in with `creds`: a token saved without a certificate is
    /// bound to the one it was used with. Reads (and may write) the keychain, so it blocks.
    pub fn signed_in(&self, creds: &Credentials) {
        (self.accepted)(&self.dir, creds);
    }

    /// Whether this computer has usable credentials for the board (the settings window's
    /// "paired?"). Reads the keychain.
    pub fn is_paired(&self) -> bool {
        self.credentials().is_ok()
    }

    /// A WebSocket to the board, over TLS trusting the pinned certificate alone, and the
    /// credentials read for it (the session signs in with its token).
    pub async fn connect(&self) -> Result<(BoardSocket, Credentials), LinkError> {
        let creds = self.read_credentials().await?;
        self.connect_as(creds).await
    }

    /// `connect` with credentials just read by `read_credentials` (a caller that also needs
    /// them before connecting reads the keychain once, not twice).
    pub async fn connect_as(
        &self,
        creds: Credentials,
    ) -> Result<(BoardSocket, Credentials), LinkError> {
        let ws = connect_pinned(&self.host, self.port, &creds.pin).await?;
        Ok((ws, creds))
    }

    /// An HTTPS client for the board's update and debug endpoints, with the credentials read now.
    pub async fn http(&self) -> Result<BoardHttp, LinkError> {
        Ok(BoardHttp::new(
            &self.host,
            self.port,
            self.read_credentials().await?,
        ))
    }

    /// One look at the board: connects (the credentials read again), signs in without taking
    /// the board from anyone (`yield`, no capabilities) and closes, all of it within `within`.
    /// This changes nothing on the board. The board checks the token first, so `Busy` still
    /// means the token is good (`bureau probe`, and the looks after an update).
    pub async fn look(&self, who: &Who, within: Duration) -> Result<Welcome, LinkError> {
        self.look_then(who, within, || {}).await
    }

    /// `look`, calling `connected` once TLS and the WebSocket are up, before the sign-in: a
    /// sign-in that then fails still tells that much (`bureau probe`).
    pub async fn look_then(
        &self,
        who: &Who,
        within: Duration,
        connected: impl FnOnce(),
    ) -> Result<Welcome, LinkError> {
        let attempt = async {
            let (mut ws, creds) = self.connect().await?;
            connected();
            let said = Self::hello_once(&mut ws, &creds, who).await;
            if !matches!(&said, Err(LinkError::Closed | LinkError::Broken(_))) {
                // Closing politely, but never waiting long for the board to answer.
                let _ = tokio::time::timeout(CLOSE_WAIT, ws.close(None)).await;
            }
            said
        };
        // The whole attempt (connect, send, wait, close) ends then: a board that keeps pinging
        // and never answers must not hold this longer.
        tokio::time::timeout(within, attempt)
            .await
            .unwrap_or_else(|_| {
                Err(LinkError::Lost(format!(
                    "the board did not answer within {} s",
                    within.as_secs_f64().ceil() as u64
                )))
            })
    }

    async fn hello_once(
        ws: &mut BoardSocket,
        creds: &Credentials,
        who: &Who,
    ) -> Result<Welcome, LinkError> {
        use futures_util::SinkExt;
        let token = creds.token.expose();
        let frame = hello(&Hello {
            token,
            version: &who.version,
            os: &who.os,
            computer: &who.computer,
            capabilities: &[],
            yield_: true,
        });
        ws.send(Ws::text(frame.encode()))
            .await
            .map_err(|_| LinkError::Closed)?;
        answer_to_hello(ws, token).await
    }
}

/// `pairing::bind_legacy`, with what went wrong in the log: the old record keeps working, so it
/// is tried again at the next sign-in.
fn bind<S: CredentialStore>(dir: &Path, creds: &Credentials, secrets: &Secrets<S>) {
    let Some(keyring) = secrets.keyring() else {
        return;
    };
    match crate::pairing::bind_legacy(dir, creds, keyring) {
        Ok(true) => tracing::info!("the saved token is now bound to the board's certificate"),
        Ok(false) => {}
        Err(e) => tracing::debug!("the saved token was not bound to its certificate: {e}"),
    }
}

/// What the board says to a `hello` just sent: the one reading of it, for `hello_once` and the
/// session.
pub(crate) async fn answer_to_hello<S>(ws: &mut S, token: &str) -> Result<Welcome, LinkError>
where
    S: futures_util::Stream<Item = Result<Ws, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    use futures_util::StreamExt;
    let deadline = tokio::time::Instant::now() + HELLO_TIMEOUT;
    let text = loop {
        match tokio::time::timeout_at(deadline, ws.next()).await {
            Ok(Some(Ok(Ws::Ping(_) | Ws::Pong(_)))) => {}
            Ok(Some(Ok(Ws::Text(t)))) => break t.to_string(),
            Ok(Some(Ok(Ws::Binary(_)))) => {
                return Err(LinkError::Lost(
                    "protocol error: the board answered hello with a binary frame".into(),
                ));
            }
            Ok(Some(Ok(_)) | None) => return Err(LinkError::Closed),
            Ok(Some(Err(e))) => return Err(LinkError::Broken(e.to_string())),
            Err(_) => {
                return Err(LinkError::Lost(format!(
                    "no answer to hello within {} s",
                    HELLO_TIMEOUT.as_secs()
                )));
            }
        }
    };
    match Message::decode(&text).map(|m| classify_reply(&m, &[token])) {
        Ok(Reply::Welcome(w)) => Ok(w),
        Ok(Reply::Busy {
            code,
            by,
            firmware,
            trial,
        }) => Err(LinkError::Busy {
            code,
            by,
            firmware,
            trial,
        }),
        Ok(Reply::Refused { code }) => Err(LinkError::Refused(code)),
        Ok(Reply::Unexpected(t)) => Err(LinkError::Lost(format!("expected welcome, got {t}"))),
        Err(e) => Err(LinkError::Lost(format!("bad answer: {e}"))),
    }
}

/// `[fe80::1]` and `fe80::1` are the same host.
pub(crate) fn bare(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
}

/// The WebSocket URL. A zone id (`fe80::1%eth0`) is for the TCP connection only; it stays out
/// of the URL (and so out of the Host header).
pub fn url(host: &str, port: u16) -> String {
    let host = bare(host);
    if host.contains(':') {
        let no_zone = host.split('%').next().unwrap_or(host);
        format!("wss://[{no_zone}]:{port}/ws")
    } else {
        format!("wss://{host}:{port}/ws")
    }
}

/// The connection from a pin alone: pairing has a certificate the person has just checked and
/// no token yet.
pub(crate) async fn connect_pinned(
    host: &str,
    port: u16,
    pin: &CertificateDer<'static>,
) -> Result<BoardSocket, LinkError> {
    tokio::time::timeout(CONNECT_TIMEOUT, async {
        let tls = tls_stream(host, port, pin).await?;
        websocket(host, port, tls).await
    })
    .await
    .map_err(|_| LinkError::Timeout)?
}

async fn tls_stream(
    host: &str,
    port: u16,
    pin: &CertificateDer<'static>,
) -> Result<TlsStream<TcpStream>, LinkError> {
    let host = bare(host);
    let tcp = TcpStream::connect((host, port))
        .await
        .map_err(|e| LinkError::Unreachable(e.to_string()))?;
    tcp.set_nodelay(true).ok();
    let config = client_config(pin.clone()).map_err(|e| LinkError::Unreachable(e.to_string()))?;
    TlsConnector::from(config)
        .connect(server_name(), tcp)
        .await
        .map_err(|e| {
            if is_certificate_error(&e) {
                LinkError::Certificate
            } else if find_rustls_error(&e).is_some() {
                LinkError::Unreachable(format!("the board failed to prove its identity: {e}"))
            } else {
                LinkError::Unreachable(e.to_string())
            }
        })
}

async fn websocket(
    host: &str,
    port: u16,
    tls: TlsStream<TcpStream>,
) -> Result<BoardSocket, LinkError> {
    let request = url(bare(host), port)
        .into_client_request()
        .map_err(|e| LinkError::Unreachable(e.to_string()))?;
    // As the Python companion: max_size=65536. The board never sends anything near this.
    let mut ws_config = WebSocketConfig::default();
    ws_config.max_message_size = Some(MAX_MESSAGE);
    ws_config.max_frame_size = Some(MAX_MESSAGE);
    let (ws, _response) =
        tokio_tungstenite::client_async_with_config(request, tls, Some(ws_config))
            .await
            .map_err(|e| LinkError::Unreachable(e.to_string()))?;
    Ok(ws)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyring::{Keyring, MemoryStore, StoredCred};
    use crate::secrets::{KEYRING_SERVICE, Token, board_credential_json};
    use crate::testing::{fixture_cert, tls_server};
    use crate::tls::{save_cert, sha256_hex};
    use futures_util::{SinkExt, StreamExt};
    use rustls::pki_types::CertificateDer;

    fn creds() -> Credentials {
        Credentials {
            token: Token::new("t"),
            pin: CertificateDer::from(
                std::fs::read(
                    crate::manifest_dir!().join("../../../protocol/fixtures/tls/tls_test.crt.der"),
                )
                .unwrap(),
            ),
        }
    }

    fn who() -> Who {
        Who {
            computer: "test".into(),
            version: "0.0.0".into(),
            os: "linux".into(),
        }
    }

    fn board(port: u16) -> BoardConfig {
        BoardConfig {
            host: "127.0.0.1".into(),
            tls_port: port,
        }
    }

    #[test]
    fn a_relative_config_folder_is_made_absolute_when_the_link_is_made() {
        // The companion moves its working folder before connecting; the link must still name
        // the folder the person gave.
        let link = BoardLink::new(Path::new("cfg"), &board(1));
        assert!(link.dir.is_absolute(), "{:?}", link.dir);
        assert!(link.dir.ends_with("cfg"));
    }

    /// A link to `port` reading its credentials from `dir` and a keychain holding `record`.
    fn saved(dir: &Path, port: u16, record: Option<&str>) -> BoardLink {
        let ring = Keyring::new(MemoryStore::default(), KEYRING_SERVICE);
        if let Some(r) = record {
            ring.set("board-token", r).unwrap();
        }
        BoardLink::new(dir, &board(port)).with_secrets(Secrets::new(Some(ring), |_| None))
    }

    fn free_port() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    }

    #[test]
    fn url_brackets_ipv6() {
        assert_eq!(url("bureau.local", 443), "wss://bureau.local:443/ws");
        assert_eq!(url("fe80::1", 443), "wss://[fe80::1]:443/ws");
        assert_eq!(url("[fe80::1]", 443), "wss://[fe80::1]:443/ws");
    }

    #[test]
    fn a_zone_id_stays_out_of_the_url_and_the_url_is_valid() {
        let u = url("fe80::1%eth0", 443);
        assert_eq!(u, "wss://[fe80::1]:443/ws");
        assert!(u.into_client_request().is_ok());
        assert_eq!(bare("[fe80::1%eth0]"), "fe80::1%eth0");
    }

    #[test]
    fn the_board_is_configs_unless_overridden() {
        let link = BoardLink::new(Path::new("x"), &board(8443));
        assert_eq!((link.host(), link.port()), ("127.0.0.1", 8443));
        let link = link.at(Some("bureau.lan"), None);
        assert_eq!((link.host(), link.port()), ("bureau.lan", 8443));
        assert_eq!(link.at(None, Some(9)).url(), "wss://bureau.lan:9/ws");
    }

    // ---- one test per kind of failure, through the link -------------------------------------

    #[tokio::test]
    async fn no_token_is_not_paired_and_nothing_is_dialled() {
        let dir = tempfile::tempdir().unwrap();
        let link = saved(dir.path(), free_port(), None);
        assert!(!link.is_paired());
        let e = link.connect().await.unwrap_err();
        assert_eq!(e, LinkError::NotPaired);
        assert_eq!(e.remedy(), Remedy::Pair);
        assert!(e.is_credentials());
        assert!(e.to_string().contains("bureau pair"), "{e}");
    }

    #[tokio::test]
    async fn unusable_saved_credentials_say_pair_again() {
        let dir = tempfile::tempdir().unwrap();
        // paired without encryption
        let plain = r#"{"v":1,"token":"good-token","transport":"plaintext","cert_sha256":""}"#;
        let e = saved(dir.path(), free_port(), Some(plain))
            .connect()
            .await
            .unwrap_err();
        assert!(
            matches!(&e, LinkError::PairAgain(m) if m.contains("pair again")),
            "{e:?}"
        );
        assert_eq!(e.remedy(), Remedy::Pair);
        // a TLS record whose certificate isn't saved
        let cert = fixture_cert("test");
        let tls = board_credential_json(&Token::new("good-token"), "tls", &sha256_hex(&cert));
        let e = saved(dir.path(), free_port(), Some(&tls))
            .connect()
            .await
            .unwrap_err();
        assert!(
            matches!(&e, LinkError::PairAgain(m) if m.contains("missing")),
            "{e:?}"
        );
    }

    #[test]
    fn a_keychain_that_cannot_be_read_is_its_own_failure() {
        struct Broken;
        impl CredentialStore for Broken {
            fn read(&self, _: &str) -> std::io::Result<Option<StoredCred>> {
                Err(std::io::Error::other("locked"))
            }
            fn write(&self, _: &str, _: &str, _: &str) -> std::io::Result<()> {
                Err(std::io::Error::other("locked"))
            }
            fn delete(&self, _: &str) -> std::io::Result<()> {
                Err(std::io::Error::other("locked"))
            }
        }
        let link = BoardLink::new(Path::new("."), &board(1)).with_secrets(Secrets::new(
            Some(Keyring::new(Broken, KEYRING_SERVICE)),
            |_| None,
        ));
        let e = link.credentials().unwrap_err();
        assert!(
            matches!(&e, LinkError::Keychain(m) if m.contains("locked")),
            "{e:?}"
        );
        assert_eq!(e.remedy(), Remedy::Fix);
    }

    #[tokio::test]
    async fn the_token_and_certificate_are_read_again_for_every_connection() {
        let dir = tempfile::tempdir().unwrap();
        let ring = Keyring::new(MemoryStore::default(), KEYRING_SERVICE);
        let link = BoardLink::new(dir.path(), &board(free_port()))
            .with_secrets(Secrets::new(Some(ring), |_| None));
        assert_eq!(link.credentials().unwrap_err(), LinkError::NotPaired);
        // Paired meanwhile (the certificate first, then the record naming it): the same link
        // sees it without being made again.
        let cert = fixture_cert("test");
        save_cert(dir.path(), &cert).unwrap();
        let record = board_credential_json(&Token::new("good-token"), "tls", &sha256_hex(&cert));
        let ring = Keyring::new(MemoryStore::default(), KEYRING_SERVICE);
        ring.set("board-token", &record).unwrap();
        let link = link.with_secrets(Secrets::new(Some(ring), |_| None));
        assert_eq!(link.credentials().unwrap().token.expose(), "good-token");
        assert!(link.is_paired());
    }

    /// An async caller reads the keychain on a blocking thread, once per call.
    #[tokio::test]
    async fn credentials_for_async_code_are_read_off_the_async_thread() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let reads = Arc::new(AtomicU32::new(0));
        let elsewhere = Arc::new(AtomicU32::new(0));
        let caller = std::thread::current().id();
        let (r, e) = (reads.clone(), elsewhere.clone());
        let mut link = BoardLink::with_credentials("127.0.0.1", free_port(), creds());
        link.read = Arc::new(move |_| {
            r.fetch_add(1, Ordering::SeqCst);
            if std::thread::current().id() != caller {
                e.fetch_add(1, Ordering::SeqCst);
            }
            Ok(creds())
        });
        let got = link.read_credentials().await.unwrap();
        assert_eq!(got.token.expose(), creds().token.expose());
        // Nobody listens on the port: the connection fails, but nothing is read again.
        assert!(link.connect_as(got).await.is_err());
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert_eq!(elsewhere.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn another_boards_certificate_is_a_certificate_failure() {
        let server = tls_server("other", |_conn| async {}).await;
        let link = BoardLink::with_credentials(
            "127.0.0.1",
            server.port,
            Credentials {
                token: Token::new("t"),
                pin: fixture_cert("test"),
            },
        );
        let e = link.connect().await.unwrap_err();
        assert_eq!(e, LinkError::Certificate);
        assert_eq!(e.remedy(), Remedy::Pair);
        assert!(
            link.http()
                .await
                .unwrap()
                .get("/x", &[], Duration::from_secs(5))
                .await
                .unwrap_err()
                == LinkError::Certificate
        );
    }

    #[tokio::test]
    async fn a_refused_connection_is_unreachable_not_a_certificate_problem() {
        let link = BoardLink::with_credentials("127.0.0.1", free_port(), creds());
        let err = link.connect().await.unwrap_err();
        assert!(matches!(err, LinkError::Unreachable(_)), "{err:?}");
        assert_eq!(err.remedy(), Remedy::Retry);
    }

    #[tokio::test]
    async fn a_server_that_hangs_up_is_unreachable_not_a_certificate_problem() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            drop(s);
        });
        let link = BoardLink::with_credentials("127.0.0.1", port, creds());
        let err = tokio::time::timeout(Duration::from_secs(10), link.connect())
            .await
            .unwrap()
            .unwrap_err();
        assert!(matches!(err, LinkError::Unreachable(_)), "{err:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_board_that_never_answers_times_out() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let _held = tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            std::future::pending::<()>().await;
            drop(s);
        });
        let link = BoardLink::with_credentials("127.0.0.1", port, creds());
        let err = link.connect().await.unwrap_err();
        assert_eq!(err, LinkError::Timeout);
        assert_eq!(err.remedy(), Remedy::Retry);
    }

    /// A board over TLS ("test") that answers `hello` with `reply` (None: hangs up).
    async fn answering(reply: Option<&'static str>) -> crate::testing::TlsServer {
        tls_server("test", move |conn| async move {
            let mut ws = tokio_tungstenite::accept_async(conn).await.unwrap();
            let _hello = ws.next().await;
            if let Some(r) = reply {
                ws.send(Ws::text(r)).await.unwrap();
            }
            let _ = ws.close(None).await;
        })
        .await
    }

    async fn hello_to(server: &crate::testing::TlsServer) -> Result<Welcome, LinkError> {
        let link = BoardLink::with_credentials(
            "127.0.0.1",
            server.port,
            Credentials {
                token: Token::new("tok-en"),
                pin: fixture_cert("test"),
            },
        );
        link.look(&who(), Duration::from_secs(10)).await
    }

    /// A look ends when it is told, however the board drags on (pings, never a word).
    #[tokio::test]
    async fn a_look_ends_within_its_time_whatever_the_board_does() {
        let server = tls_server("test", |conn| async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(conn).await else {
                return;
            };
            let Some(Ok(Ws::Text(_))) = ws.next().await else {
                return;
            };
            // Each ping restarts the 5 s wait for a frame, so only the look's own time ends it.
            while ws.send(Ws::Ping(Vec::new().into())).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        let link = BoardLink::with_credentials("127.0.0.1", server.port, creds());
        let started = std::time::Instant::now();
        let got = link.look(&who(), Duration::from_millis(800)).await;
        assert!(matches!(got, Err(LinkError::Lost(_))), "{got:?}");
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    /// `look_then` says TLS and the WebSocket were up even when the sign-in then fails; not
    /// when the connection itself fails.
    #[tokio::test]
    async fn a_look_says_it_connected_before_the_sign_in() {
        let s = answering(None).await;
        let link = BoardLink::with_credentials("127.0.0.1", s.port, creds());
        let mut up = false;
        let got = link
            .look_then(&who(), Duration::from_secs(10), || up = true)
            .await;
        assert!(got.is_err() && up, "{got:?}");
        let other = BoardLink::with_credentials("127.0.0.1", s.port, {
            let mut c = creds();
            c.pin = fixture_cert("other");
            c
        });
        let mut up = false;
        let got = other
            .look_then(&who(), Duration::from_secs(10), || up = true)
            .await;
        assert!(matches!(got, Err(LinkError::Certificate)) && !up, "{got:?}");
    }

    #[tokio::test]
    async fn a_welcome_signs_in() {
        let s = answering(Some(
            r#"{"v":1,"type":"welcome","data":{"firmware":"1.2.3"}}"#,
        ))
        .await;
        assert_eq!(
            hello_to(&s).await.unwrap().firmware.as_deref(),
            Some("1.2.3")
        );
    }

    #[tokio::test]
    async fn another_companion_on_the_board_is_busy_and_means_wait() {
        let s = answering(Some(
            r#"{"v":1,"type":"error","data":{"code":"busy","by":"DESK"}}"#,
        ))
        .await;
        let e = hello_to(&s).await.unwrap_err();
        assert_eq!(
            e,
            LinkError::Busy {
                code: "busy".into(),
                by: "DESK".into(),
                firmware: None,
                trial: None,
            }
        );
        assert_eq!(
            e.to_string(),
            "another companion (on DESK) is using the board"
        );
        assert_eq!(e.remedy(), Remedy::Wait);
    }

    #[tokio::test]
    async fn a_refused_token_means_pair_again() {
        let s = answering(Some(
            r#"{"v":1,"type":"error","data":{"code":"bad_token"}}"#,
        ))
        .await;
        let e = hello_to(&s).await.unwrap_err();
        assert_eq!(e, LinkError::Refused("bad_token".into()));
        assert_eq!(e.remedy(), Remedy::Pair);
    }

    #[tokio::test]
    async fn a_board_that_hangs_up_after_hello_is_lost() {
        let s = answering(None).await;
        let e = hello_to(&s).await.unwrap_err();
        assert!(
            matches!(e, LinkError::Closed | LinkError::Broken(_)),
            "{e:?}"
        );
        assert_eq!(e.remedy(), Remedy::Retry);
    }
}
