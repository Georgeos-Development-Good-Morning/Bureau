//! HTTPS calls to the board (the firmware update), on reqwest: TLS trusting the pinned
//! certificate alone (the rustls config of `tls::client_config`, handed over whole), the fixed
//! name `bureau-board.invalid` resolved to the board's address by hand so the name checked is
//! always the pinned one, the token in `X-Bureau-Token`, no redirects followed, no proxy.
//! A name that stops resolving between two requests doesn't lose the board: the address it last
//! answered from is used (the pinned certificate still decides who it is).
//! Handed out by the Board link (`BoardLink::http`), which reads the credentials for it; every
//! failure is a `LinkError`.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Body, Client, Method};

use crate::credentials::Credentials;
use crate::link::{self, CONNECT_TIMEOUT, LinkError};

use crate::tls::{self, is_certificate_error};

/// What is kept of an answer's body (a message or a few dozen bytes of JSON).
pub const BODY_LIMIT: usize = 2048;
const WRITE_CHUNK: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    /// At most `BODY_LIMIT` bytes; empty for a redirect.
    pub body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct BoardHttp {
    host: String,
    port: u16,
    creds: Credentials,
    /// Where the board last answered, with its pinned certificate.
    answered_at: Arc<Mutex<Vec<SocketAddr>>>,
}

fn clean(text: &str) -> bool {
    !text.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0))
}

/// Headers the client sets itself; a caller's copy is ignored.
fn is_ours(name: &str) -> bool {
    [
        "host",
        "content-length",
        "connection",
        "transfer-encoding",
        "x-bureau-token",
    ]
    .iter()
    .any(|n| name.eq_ignore_ascii_case(n))
}

impl BoardHttp {
    pub(crate) fn new(host: &str, port: u16, creds: Credentials) -> Self {
        Self {
            host: host.to_string(),
            port,
            creds,
            answered_at: Arc::default(),
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// The token this client signs its requests with (to scrub it out of what the board says).
    pub fn token(&self) -> &str {
        self.creds.token.expose()
    }

    fn authority(&self) -> String {
        let bare = link::bare(&self.host);
        let name = if bare.contains(':') {
            format!("[{}]", bare.split('%').next().unwrap_or(bare))
        } else {
            bare.to_string()
        };
        if self.port == 443 {
            name
        } else {
            format!("{name}:{}", self.port)
        }
    }

    fn check(method: &str, path: &str, headers: &[(&str, &str)]) -> Result<Method, LinkError> {
        if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(LinkError::BadRequest("invalid method"));
        }
        if !path.starts_with('/') || !clean(path) || path.contains(' ') {
            return Err(LinkError::BadRequest("invalid path"));
        }
        for (name, value) in headers {
            if name.is_empty() || !clean(name) || name.contains(':') || !clean(value) {
                return Err(LinkError::BadRequest("invalid header"));
            }
        }
        Method::from_bytes(method.as_bytes()).map_err(|_| LinkError::BadRequest("invalid method"))
    }

    /// One request, one answer, within `limit` in all. `body` goes out in pieces; `progress`
    /// is told how many bytes of it have been handed to the connection. HTTP error statuses
    /// are returned, not raised: the caller decides what 401 or 403 means.
    pub async fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        limit: Duration,
        progress: &mut (dyn FnMut(usize) + Send),
    ) -> Result<Reply, LinkError> {
        self.request_keeping(method, path, headers, body, limit, BODY_LIMIT, progress)
            .await
    }

    /// `request` keeping up to `keep` bytes of the answer's body instead of `BODY_LIMIT` (the
    /// debug screenshot is 750 KB). The rest of a longer body is not read.
    #[allow(clippy::too_many_arguments)]
    pub async fn request_keeping(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        limit: Duration,
        keep: usize,
        progress: &mut (dyn FnMut(usize) + Send),
    ) -> Result<Reply, LinkError> {
        let method = Self::check(method, path, headers)?;
        let has_body = !body.is_empty() || method == Method::POST;
        let addrs = self.addresses().await?;
        let client = self.client(&addrs, limit)?;
        let url = format!("https://{}:{}{path}", tls::SERVER_NAME, self.port);
        let mut req = client
            .request(method, url)
            .header("host", self.authority())
            .header("connection", "close")
            .header("x-bureau-token", self.creds.token.expose());
        for (name, value) in headers.iter().filter(|(n, _)| !is_ours(n)) {
            req = req.header(*name, *value);
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<usize>();
        if has_body {
            req = req
                .header("content-length", body.len())
                .body(upload(Arc::new(body.to_vec()), tx));
        }
        let exchange = async {
            let mut resp = req.send().await.map_err(|e| failed(e, limit))?;
            let status = resp.status().as_u16();
            let mut kept = Vec::new();
            if !(300..400).contains(&status) && status != 204 && status != 304 {
                while kept.len() < keep {
                    match resp.chunk().await.map_err(|e| failed(e, limit))? {
                        Some(chunk) => kept.extend_from_slice(&chunk),
                        None => break,
                    }
                }
                kept.truncate(keep); // enough is kept; the rest is not read
            }
            Ok(Reply { status, body: kept })
        };
        tokio::pin!(exchange);
        let outcome = tokio::time::timeout(limit, async {
            loop {
                tokio::select! {
                    Some(n) = rx.recv() => progress(n),
                    done = &mut exchange => break done,
                }
            }
        })
        .await
        .map_err(|_| LinkError::AnswerTimeout(limit))?;
        while let Ok(n) = rx.try_recv() {
            progress(n);
        }
        if outcome.is_ok() {
            *self.answered_at.lock().unwrap() = addrs;
        }
        outcome
    }

    /// `request` without a body or progress.
    pub async fn get(
        &self,
        path: &str,
        headers: &[(&str, &str)],
        limit: Duration,
    ) -> Result<Reply, LinkError> {
        self.request("GET", path, headers, &[], limit, &mut |_| {})
            .await
    }

    /// `get` keeping up to `keep` bytes of the body (a caller that asks for one more than its
    /// maximum can tell that the answer was longer).
    pub async fn get_keeping(
        &self,
        path: &str,
        headers: &[(&str, &str)],
        limit: Duration,
        keep: usize,
    ) -> Result<Reply, LinkError> {
        self.request_keeping("GET", path, headers, &[], limit, keep, &mut |_| {})
            .await
    }

    /// The board's addresses: looked up now, or where it last answered when the lookup fails
    /// (an mDNS name can be lost for a moment, between the Allow and the image too).
    async fn addresses(&self) -> Result<Vec<SocketAddr>, LinkError> {
        self.look_up().await.or_else(|e| {
            let known = self.answered_at.lock().unwrap().clone();
            if known.is_empty() { Err(e) } else { Ok(known) }
        })
    }

    async fn look_up(&self) -> Result<Vec<SocketAddr>, LinkError> {
        let addrs: Vec<SocketAddr> = tokio::time::timeout(
            CONNECT_TIMEOUT,
            tokio::net::lookup_host((link::bare(&self.host), self.port)),
        )
        .await
        .map_err(|_| LinkError::Timeout)?
        .map_err(|e| LinkError::Unreachable(e.to_string()))?
        .collect();
        if addrs.is_empty() {
            return Err(LinkError::Unreachable("no address for the board".into()));
        }
        Ok(addrs)
    }

    /// A client for one exchange: the pinned TLS config, the fixed name, no proxy, no redirects,
    /// no connection kept.
    fn client(&self, addrs: &[SocketAddr], limit: Duration) -> Result<Client, LinkError> {
        let config = tls::client_config(self.creds.pin.clone())
            .map_err(|e| LinkError::Unreachable(e.to_string()))?;
        Client::builder()
            .use_preconfigured_tls((*config).clone())
            .resolve_to_addrs(tls::SERVER_NAME, addrs)
            .no_proxy()
            .https_only(true)
            .redirect(Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(limit)
            .pool_max_idle_per_host(0)
            .build()
            .map_err(|e| LinkError::Unreachable(e.to_string()))
    }
}

/// The image as a stream of pieces, each reported on `tx` as it is taken up.
fn upload(data: Arc<Vec<u8>>, tx: tokio::sync::mpsc::UnboundedSender<usize>) -> Body {
    let pieces = futures_util::stream::unfold(0usize, move |sent| {
        let data = data.clone();
        let tx = tx.clone();
        async move {
            if sent >= data.len() {
                return None;
            }
            let end = (sent + WRITE_CHUNK).min(data.len());
            let _ = tx.send(end);
            Some((Ok::<_, std::io::Error>(data[sent..end].to_vec()), end))
        }
    });
    Body::wrap_stream(pieces)
}

fn failed(e: reqwest::Error, limit: Duration) -> LinkError {
    if is_certificate_error(&e) {
        return LinkError::Certificate;
    }
    if e.is_timeout() {
        return if e.is_connect() {
            LinkError::Timeout
        } else {
            LinkError::AnswerTimeout(limit)
        };
    }
    if e.is_connect() {
        return LinkError::Unreachable(chain(&e));
    }
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(&e);
    while let Some(err) = cur {
        if err.downcast_ref::<std::io::Error>().is_some() {
            return LinkError::Broken(chain(&e));
        }
        cur = err.source();
    }
    LinkError::BadReply("not a usable HTTP answer")
}

/// The error and its causes on one line (reqwest's own text hides them).
fn chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut text = e.to_string();
    let mut cur = e.source();
    while let Some(err) = cur {
        text.push_str(": ");
        text.push_str(&err.to_string());
        cur = err.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::Token;
    use crate::testing::{Conn, fixture_cert, tls_server};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn board(port: u16, identity: &str) -> BoardHttp {
        BoardHttp::new(
            "127.0.0.1",
            port,
            Credentials {
                token: Token::new("s3cret-token"),
                pin: fixture_cert(identity),
            },
        )
    }

    /// The request head (lowercased header names), and the body when it has a Content-Length.
    async fn read_request(conn: &mut Conn) -> (String, Vec<u8>) {
        let mut buf = Vec::new();
        let mut piece = [0u8; 4096];
        let end = loop {
            if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break at;
            }
            let n = conn.read(&mut piece).await.unwrap();
            assert!(n > 0, "the client closed before finishing its headers");
            buf.extend_from_slice(&piece[..n]);
        };
        let mut head = String::from_utf8(buf[..end].to_vec()).unwrap();
        head.push_str("\r\n"); // so every header line ends the same way
        let mut body = buf[end + 4..].to_vec();
        let want: usize = head
            .lines()
            .find_map(|l| {
                l.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|v| v.trim().parse().unwrap())
            })
            .unwrap_or(0);
        while body.len() < want {
            let n = conn.read(&mut piece).await.unwrap();
            assert!(n > 0, "the client closed before finishing its body");
            body.extend_from_slice(&piece[..n]);
        }
        (head, body)
    }

    async fn reply(conn: &mut Conn, status_line: &str, extra: &str, body: &str) {
        let text = format!(
            "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",
            body.len()
        );
        conn.write_all(text.as_bytes()).await.unwrap();
        conn.flush().await.unwrap();
    }

    const LIMIT: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn a_get_carries_the_token_and_reads_the_answer() {
        let seen = Arc::new(Mutex::new(String::new()));
        let log = seen.clone();
        let server = tls_server("test", move |mut conn| {
            let log = log.clone();
            async move {
                let (head, _) = read_request(&mut conn).await;
                *log.lock().unwrap() = head;
                reply(
                    &mut conn,
                    "200 OK",
                    "Content-Type: application/json\r\n",
                    "{\"state\":\"asking\"}\n",
                )
                .await;
            }
        })
        .await;
        let r = board(server.port, "test")
            .get(
                "/update/status",
                &[("X-Bureau-Grant", "0123456789abcdef")],
                LIMIT,
            )
            .await
            .unwrap();
        assert_eq!(
            (r.status, r.body.as_slice()),
            (200, b"{\"state\":\"asking\"}\n".as_slice())
        );
        let head = seen.lock().unwrap().clone();
        assert!(
            head.starts_with("GET /update/status HTTP/1.1\r\n"),
            "{head}"
        );
        let lower = head.to_ascii_lowercase();
        assert!(
            lower.contains("\r\nx-bureau-token: s3cret-token\r\n"),
            "{head}"
        );
        assert!(
            lower.contains("\r\nx-bureau-grant: 0123456789abcdef\r\n"),
            "{head}"
        );
        assert!(
            lower.contains(&format!("\r\nhost: 127.0.0.1:{}\r\n", server.port)),
            "{head}"
        );
        assert!(lower.contains("\r\nconnection: close\r\n"), "{head}");
        assert!(
            !lower.contains("content-length"),
            "a GET has no body: {head}"
        );
    }

    #[tokio::test]
    async fn a_post_sends_the_body_and_reports_progress() {
        let got = Arc::new(Mutex::new((String::new(), Vec::new())));
        let log = got.clone();
        let server = tls_server("test", move |mut conn| {
            let log = log.clone();
            async move {
                let (head, body) = read_request(&mut conn).await;
                *log.lock().unwrap() = (head, body);
                reply(
                    &mut conn,
                    "200 OK",
                    "",
                    "updated; the board is restarting\n",
                )
                .await;
            }
        })
        .await;
        let image: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let mut marks = Vec::new();
        let r = board(server.port, "test")
            .request(
                "POST",
                "/update",
                &[
                    ("Content-Type", "application/octet-stream"),
                    ("X-Bureau-Token", "ignored"),
                    ("Host", "evil"),
                ],
                &image,
                LIMIT,
                &mut |n| marks.push(n),
            )
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        let (head, body) = got.lock().unwrap().clone();
        assert_eq!(body, image);
        let lower = head.to_ascii_lowercase();
        assert!(lower.contains("\r\ncontent-length: 100000\r\n"), "{head}");
        assert!(
            lower.contains("content-type: application/octet-stream"),
            "{head}"
        );
        assert_eq!(lower.matches("x-bureau-token").count(), 1, "{head}");
        assert!(
            lower.contains("s3cret-token") && !lower.contains("ignored") && !lower.contains("evil"),
            "{head}"
        );
        assert_eq!(marks.last(), Some(&100_000));
        assert!(marks.windows(2).all(|w| w[0] < w[1]), "{marks:?}");
    }

    /// A name that can't be looked up, refused before any question goes out (a label is at most
    /// 63 characters).
    fn no_such_name() -> String {
        format!("{}.local", "x".repeat(64))
    }

    #[tokio::test]
    async fn a_name_that_stops_resolving_does_not_lose_a_board_that_has_answered() {
        // Seen on 2026-12-24: the board said "allowed", then "No such host is known" for the image.
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            reply(&mut conn, "200 OK", "", "ok").await;
        })
        .await;
        let mut b = board(server.port, "test");
        b.get("/update/status", &[], LIMIT).await.unwrap();
        b.host = no_such_name();
        let r = b
            .request("POST", "/update", &[], b"image", LIMIT, &mut |_| {})
            .await
            .unwrap();
        assert_eq!(r.status, 200);
    }

    #[tokio::test]
    async fn a_name_that_never_resolved_is_unreachable() {
        let mut b = board(1, "test");
        b.host = no_such_name();
        let e = b.get("/update/status", &[], LIMIT).await.unwrap_err();
        assert!(matches!(e, LinkError::Unreachable(_)), "{e:?}");
    }

    #[tokio::test]
    async fn an_address_where_another_board_answered_is_not_remembered() {
        let server = tls_server("other", |_conn| async {}).await;
        let mut b = board(server.port, "test");
        let e = b.get("/update/status", &[], LIMIT).await.unwrap_err();
        assert!(matches!(e, LinkError::Certificate), "{e:?}");
        b.host = no_such_name();
        let e = b.get("/update/status", &[], LIMIT).await.unwrap_err();
        assert!(matches!(e, LinkError::Unreachable(_)), "{e:?}");
    }

    #[tokio::test]
    async fn error_statuses_are_answers_not_errors() {
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            reply(&mut conn, "401 Unauthorized", "", "bad token").await;
        })
        .await;
        let r = board(server.port, "test")
            .get("/update/request", &[], LIMIT)
            .await
            .unwrap();
        assert_eq!(
            (r.status, r.body.as_slice()),
            (401, b"bad token".as_slice())
        );
    }

    #[tokio::test]
    async fn a_redirect_is_returned_not_followed() {
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            reply(
                &mut conn,
                "302 Found",
                "Location: http://elsewhere.invalid/\r\n",
                "moved",
            )
            .await;
        })
        .await;
        let r = board(server.port, "test")
            .get("/update", &[], LIMIT)
            .await
            .unwrap();
        assert_eq!((r.status, r.body.len()), (302, 0));
    }

    #[tokio::test]
    async fn a_chunked_answer_is_decoded() {
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            conn.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n5;ext=1\r\npedia\r\n0\r\n\r\n")
                .await
                .unwrap();
        })
        .await;
        let r = board(server.port, "test")
            .get("/x", &[], LIMIT)
            .await
            .unwrap();
        assert_eq!(r.body, b"Wikipedia");
    }

    #[tokio::test]
    async fn a_long_body_is_cut_at_the_limit() {
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            reply(&mut conn, "200 OK", "", &"x".repeat(10_000)).await;
        })
        .await;
        let r = board(server.port, "test")
            .get("/x", &[], LIMIT)
            .await
            .unwrap();
        assert_eq!(r.body.len(), BODY_LIMIT);
    }

    #[tokio::test]
    async fn an_answer_that_is_not_http_is_refused() {
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            conn.write_all(b"SSH-2.0-OpenSSH\r\n\r\n").await.unwrap();
        })
        .await;
        let e = board(server.port, "test")
            .get("/x", &[], LIMIT)
            .await
            .unwrap_err();
        assert!(matches!(e, LinkError::BadReply(_)), "{e:?}");
    }

    #[tokio::test]
    async fn another_boards_certificate_stops_everything_before_a_byte_is_sent() {
        let bytes_after_handshake = Arc::new(Mutex::new(0usize));
        let count = bytes_after_handshake.clone();
        let server = tls_server("other", move |mut conn| {
            let count = count.clone();
            async move {
                let mut sink = Vec::new();
                let _ = conn.read_to_end(&mut sink).await;
                *count.lock().unwrap() += sink.len();
            }
        })
        .await;
        let e = board(server.port, "test")
            .get("/update/request", &[], LIMIT)
            .await
            .unwrap_err();
        assert!(matches!(e, LinkError::Certificate), "{e:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            *bytes_after_handshake.lock().unwrap(),
            0,
            "the token must not leave"
        );
    }

    #[tokio::test]
    async fn a_board_that_never_answers_times_out() {
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            std::future::pending::<()>().await;
        })
        .await;
        let e = board(server.port, "test")
            .get("/x", &[], Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(matches!(e, LinkError::AnswerTimeout(_)), "{e:?}");
    }

    #[tokio::test]
    async fn a_refusal_before_the_whole_image_is_read_is_reported() {
        // The board answers 400 after the headers, then reads on until the sender is done
        // (as a polite server does).
        let server = tls_server("test", |mut conn| async move {
            let mut piece = [0u8; 4096];
            let mut head = Vec::new();
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = conn.read(&mut piece).await.unwrap();
                head.extend_from_slice(&piece[..n]);
            }
            reply(
                &mut conn,
                "400 Bad Request",
                "",
                "wrong size for a firmware file",
            )
            .await;
            while conn.read(&mut piece).await.is_ok_and(|n| n > 0) {}
        })
        .await;
        let image = vec![0xE9u8; 3_000_000];
        let r = board(server.port, "test")
            .request("POST", "/update", &[], &image, LIMIT, &mut |_| {})
            .await
            .unwrap();
        assert_eq!(
            (r.status, r.body.as_slice()),
            (400, b"wrong size for a firmware file".as_slice())
        );
    }

    #[tokio::test]
    async fn a_board_that_hangs_up_on_an_image_never_hangs_the_sender() {
        // An impolite board (the firmware's refusal closes the socket with the image unread):
        // either its answer is recovered or the broken connection is reported, within the limit.
        let server = tls_server("test", |mut conn| async move {
            let mut piece = [0u8; 4096];
            let mut head = Vec::new();
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = conn.read(&mut piece).await.unwrap();
                head.extend_from_slice(&piece[..n]);
            }
            reply(
                &mut conn,
                "403 Forbidden",
                "",
                "not allowed on the board (ask again)",
            )
            .await;
        })
        .await;
        let image = vec![0xE9u8; 3_000_000];
        let r = board(server.port, "test")
            .request("POST", "/update", &[], &image, LIMIT, &mut |_| {})
            .await;
        match r {
            Ok(reply) => assert_eq!(reply.status, 403),
            Err(e) => assert!(matches!(e, LinkError::Broken(_)), "{e:?}"),
        }
    }

    #[tokio::test]
    async fn bad_requests_never_reach_the_network() {
        let b = BoardHttp::new(
            "127.0.0.1",
            1,
            Credentials {
                token: Token::new("t"),
                pin: fixture_cert("test"),
            },
        );
        for (path, header) in [
            ("no-slash", ("A", "b")),
            ("/a b", ("A", "b")),
            ("/a\r\nX: y", ("A", "b")),
            ("/ok", ("A\r\nB", "c")),
            ("/ok", ("A", "b\r\nInjected: 1")),
            ("/ok", ("A:B", "c")),
        ] {
            let e = b.get(path, &[header], LIMIT).await.unwrap_err();
            assert!(
                matches!(e, LinkError::BadRequest(_)),
                "{path:?} {header:?}: {e:?}"
            );
        }
        let e = b
            .request("post", "/ok", &[], &[], LIMIT, &mut |_| {})
            .await
            .unwrap_err();
        assert!(matches!(e, LinkError::BadRequest(_)));
    }

    #[test]
    fn the_host_header_brackets_ipv6_and_drops_the_zone_and_the_default_port() {
        let c = |host: &str, port| {
            BoardHttp::new(
                host,
                port,
                Credentials {
                    token: Token::new("t"),
                    pin: fixture_cert("test"),
                },
            )
            .authority()
        };
        assert_eq!(c("bureau.local", 443), "bureau.local");
        assert_eq!(c("bureau.local", 8443), "bureau.local:8443");
        assert_eq!(c("fe80::1%eth0", 8443), "[fe80::1]:8443");
        assert_eq!(c("[fe80::1]", 443), "[fe80::1]");
    }
}
