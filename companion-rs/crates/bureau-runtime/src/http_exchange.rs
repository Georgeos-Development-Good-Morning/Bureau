//! One HTTPS exchange with a host on the internet, for the doors that decide who may be asked
//! (`github_http`, `web_http`, `calendar_http`): they give the redirects they accept and refuse
//! what they don't; everything after that is here and the same for all. Never used for the board
//! (`bureau_core::boardhttp`).
//!
//! What is held: TLS verified against the system's roots, the system's proxy honoured, no
//! `Referer`, the reply capped, one deadline for the whole exchange, and an error text that never
//! carries the address or a header. The client stays inside this module: a door holds an
//! `HttpExchange`, which can do no more than `ask`.

use bureau_core::web::{Method, WebError, WebReply, WebRequest};
use reqwest::redirect::Policy;

const USER_AGENT: &str = concat!("bureau/", env!("CARGO_PKG_VERSION"));

/// How much of a 403's text is read, and for how long: GitHub names its secondary rate limit
/// there, often with no header that does.
const REFUSAL_TEXT: usize = 4096;
const REFUSAL_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Clone)]
pub(crate) struct HttpExchange {
    client: reqwest::Client,
    /// The runtime this was made on, for a caller on a plain thread of no runtime's own (the
    /// lights' scene fetcher).
    runtime: Option<tokio::runtime::Handle>,
    wording: Option<Wording>,
}

/// How a door words its errors, when the host's own name is not what a person knows it by.
#[derive(Clone, Copy)]
struct Wording {
    who: &'static str,
    /// What a refused redirect is.
    strayed: &'static str,
}

impl HttpExchange {
    /// With `policy` for redirects. If the client can't be built there is none (the text carries
    /// no address): never a default one, which would follow any redirect, anywhere.
    pub fn new(policy: Policy) -> Result<Self, String> {
        Self::build(base_builder(policy))
    }

    /// For one hop of a door that follows redirects itself (`calendar_http`): no redirect is
    /// followed, and `domain` is reached only at `addrs`, the addresses the door checked. Behind
    /// a system proxy it is the proxy that looks the name up.
    pub fn pinned(domain: &str, addrs: &[std::net::SocketAddr]) -> Result<Self, String> {
        Self::build(base_builder(Policy::none()).resolve_to_addrs(domain, addrs))
    }

    fn build(builder: reqwest::ClientBuilder) -> Result<Self, String> {
        let client = builder
            .build()
            .map_err(|e| format!("couldn't set up the HTTPS client: {}", e.without_url()))?;
        Ok(Self {
            client,
            runtime: tokio::runtime::Handle::try_current().ok(),
            wording: None,
        })
    }

    /// Errors name `who` instead of the host, and `strayed` is the text of a refused redirect.
    pub fn worded(mut self, who: &'static str, strayed: &'static str) -> Self {
        self.wording = Some(Wording { who, strayed });
        self
    }

    /// The exchange, with no check of where the request goes: the door does that first. Every
    /// status is a reply; the body is read (and capped) for a 2xx, and the start of it for a 403
    /// (`REFUSAL_TEXT`), so an error status never costs a download.
    ///
    /// Blocking: called from a worker thread (one made with `spawn_blocking`, or a plain one),
    /// never from async code.
    pub fn ask(&self, request: &WebRequest<'_>) -> Result<WebReply, WebError> {
        let runtime = tokio::runtime::Handle::try_current()
            .ok()
            .or_else(|| self.runtime.clone())
            .ok_or_else(|| WebError::Failed("no async runtime to run the request on".into()))?;
        runtime.block_on(async {
            tokio::time::timeout(request.timeout, self.exchange(request))
                .await
                .map_err(|_| WebError::Failed(format!("{} timed out", self.who(request))))?
        })
    }

    async fn exchange(&self, request: &WebRequest<'_>) -> Result<WebReply, WebError> {
        let failed = |e| self.failed(request, e);
        let mut builder = match request.method {
            Method::Get => self.client.get(request.url),
            Method::Post => self.client.post(request.url),
        };
        for (name, value) in request.headers {
            builder = builder.header(*name, *value);
        }
        if let Some(body) = request.body {
            builder = builder.body(body.to_vec());
        }
        let mut reply = builder.send().await.map_err(failed)?;
        let status = reply.status().as_u16();
        let headers = reply
            .headers()
            .iter()
            .take(64)
            .filter_map(|(n, v)| Some((n.as_str().to_owned(), v.to_str().ok()?.to_owned())))
            .collect();
        let mut body = Vec::new();
        if reply.status().is_success() {
            let max = request.max_bytes;
            let over = || WebError::Failed(format!("reply is over {} KB", max / 1024));
            if reply.content_length().is_some_and(|n| n > max as u64) {
                return Err(over());
            }
            while let Some(chunk) = reply.chunk().await.map_err(failed)? {
                body.extend_from_slice(&chunk);
                if body.len() > max {
                    return Err(over());
                }
            }
        } else if status == 403 {
            // Best effort: the status is the answer, with or without its text.
            let _ = tokio::time::timeout(REFUSAL_WAIT, async {
                while let Ok(Some(chunk)) = reply.chunk().await {
                    let room = REFUSAL_TEXT - body.len();
                    body.extend_from_slice(&chunk[..chunk.len().min(room)]);
                    if body.len() == REFUSAL_TEXT {
                        break;
                    }
                }
            })
            .await;
        }
        Ok(WebReply {
            status,
            headers,
            body,
        })
    }

    /// Who was asked, as an error names them: never more of the address than its host.
    fn who(&self, request: &WebRequest<'_>) -> String {
        match self.wording {
            Some(w) => w.who.into(),
            None => reqwest::Url::parse(request.url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_else(|| "the service".into()),
        }
    }

    fn failed(&self, request: &WebRequest<'_>, e: reqwest::Error) -> WebError {
        let e = e.without_url(); // nothing in an error text should carry an address or a key
        let who = self.who(request);
        WebError::Failed(if e.is_timeout() {
            format!("{who} timed out")
        } else if e.is_redirect() {
            match self.wording {
                Some(w) => w.strayed.into(),
                None => {
                    format!("{who} redirected to somewhere that is not allowed, or too many times")
                }
            }
        } else if e.is_connect() {
            format!("couldn't reach {who}")
        } else if e.is_body() || e.is_decode() {
            format!("{who} sent an incomplete response")
        } else {
            format!(
                "couldn't talk to {who} ({})",
                bureau_core::text::printable(&e.to_string(), 120)
            )
        })
    }
}

/// A client for one hop of a check that judged addresses itself (`uptime_http.rs`, which reads no
/// body and follows redirects by hand, so it has an exchange of its own): it never follows a
/// redirect, ignores the system's proxy (a proxy would look the name up again), and reaches
/// `domain` only at `addrs`, the addresses that were checked (`domain` is None for an IP literal,
/// which needs no lookup). The URL keeps its name, so TLS still verifies that name.
pub(crate) fn build_pinned_client(
    domain: Option<&str>,
    addrs: &[std::net::SocketAddr],
) -> Result<reqwest::Client, reqwest::Error> {
    let mut builder = base_builder(Policy::none()).no_proxy();
    if let Some(domain) = domain {
        builder = builder.resolve_to_addrs(domain, addrs);
    }
    builder.build()
}

fn base_builder(policy: Policy) -> reqwest::ClientBuilder {
    // reqwest is built without a bundled TLS provider: use the one this program uses.
    let _ = std::sync::Arc::unwrap_or_clone(bureau_core::tls::provider()).install_default();
    reqwest::Client::builder()
        .redirect(policy)
        // reqwest's default sets `Referer` to the page that redirected, which would hand the
        // first address (a site's own path or key) to wherever it points next.
        .referer(false)
        .user_agent(USER_AGENT)
}

/// A loopback server for the doors' tests, and asking it past a door's own rule.
#[cfg(test)]
pub(crate) mod testing {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    pub type Heads = Arc<Mutex<Vec<String>>>;

    /// A server that answers every request with `reply` (raw bytes) and records each request head.
    pub async fn serve(reply: Vec<u8>) -> (u16, Heads) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let heads: Heads = Arc::default();
        let log = heads.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let (reply, log) = (reply.clone(), log.clone());
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    log.lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                    let _ = s.write_all(&reply).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        (port, heads)
    }

    pub fn http(status: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    /// A server that answers every request with a redirect to `to`.
    pub async fn redirecting_to(to: &str) -> (u16, Heads) {
        serve(
            format!(
                "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .into_bytes(),
        )
        .await
    }

    /// A GET on a worker thread, as the feeds do it.
    pub async fn ask(
        exchange: &HttpExchange,
        url: &str,
        headers: &'static [(&'static str, &'static str)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, WebError> {
        let (exchange, url) = (exchange.clone(), url.to_string());
        tokio::task::spawn_blocking(move || {
            exchange
                .ask(&WebRequest::get(&url, headers, max_bytes, timeout))?
                .into_body()
        })
        .await
        .unwrap()
    }

    /// Every text a person can read when an exchange fails, word for word, with `who` as the name
    /// of who was asked.
    pub async fn assert_error_texts(exchange: &HttpExchange, who: &str) {
        let long = Duration::from_secs(5);
        let fails = async |port: u16, headers, timeout| {
            let url = format!("http://127.0.0.1:{port}/x?key=SECRET");
            ask(exchange, &url, headers, 2048, timeout)
                .await
                .unwrap_err()
                .to_string()
        };
        let (port, _) = serve(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc".to_vec()).await;
        assert_eq!(
            fails(port, &[], long).await,
            format!("{who} sent an incomplete response")
        );

        let (port, _) = serve(http("200 OK", &"x".repeat(5000))).await;
        assert_eq!(fails(port, &[], long).await, "reply is over 2 KB");

        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        assert_eq!(
            fails(port, &[], long).await,
            format!("couldn't reach {who}")
        );
        assert_eq!(
            fails(port, &[("not a name", "SECRET")], long).await,
            format!("couldn't talk to {who} (builder error)")
        );

        // The kernel accepts; nobody answers.
        let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = silent.local_addr().unwrap().port();
        assert_eq!(
            fails(port, &[], Duration::from_millis(200)).await,
            format!("{who} timed out")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{ask, http, serve};
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const LONG: Duration = Duration::from_secs(5);

    fn exchange() -> HttpExchange {
        HttpExchange::new(Policy::none()).unwrap()
    }

    /// Any request, on a worker thread.
    async fn send(
        method: Method,
        url: String,
        headers: &'static [(&'static str, &'static str)],
        body: Option<&'static [u8]>,
    ) -> WebReply {
        let exchange = exchange();
        tokio::task::spawn_blocking(move || {
            exchange.ask(&WebRequest {
                method,
                body,
                ..WebRequest::get(&url, headers, 100, LONG)
            })
        })
        .await
        .unwrap()
        .unwrap()
    }

    /// GitHub says only in the text of a 403 that it is a rate limit (its secondary one).
    #[tokio::test]
    async fn the_start_of_a_403_s_text_comes_back_and_no_other_error_s() {
        let get = async |reply: Vec<u8>| {
            let (port, _) = serve(reply).await;
            send(Method::Get, format!("http://127.0.0.1:{port}/"), &[], None).await
        };
        let limit = "You have exceeded a secondary rate limit.";
        let reply = get(http("403 Forbidden", limit)).await;
        assert_eq!((reply.status, reply.body), (403, limit.into()));
        let reply = get(http("403 Forbidden", &"x".repeat(100_000))).await;
        assert_eq!((reply.status, reply.body.len()), (403, REFUSAL_TEXT));
        // cut short: still a 403
        let cut = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 100\r\n\r\nabc".to_vec();
        let reply = get(cut).await;
        assert_eq!((reply.status, reply.body), (403, b"abc".to_vec()));
        let reply = get(http("500 Internal Server Error", limit)).await;
        assert_eq!((reply.status, reply.body), (500, Vec::new()));
    }

    #[tokio::test]
    async fn a_reply_comes_back_whole_with_our_headers() {
        let (port, heads) = serve(http("200 OK", "hello")).await;
        let url = format!("http://127.0.0.1:{port}/x?a=1");
        let got = ask(&exchange(), &url, &[("apiKey", "k-1234")], 100, LONG).await;
        assert_eq!(got, Ok(b"hello".to_vec()));
        let head = heads.lock().unwrap()[0].clone();
        assert!(head.starts_with("GET /x?a=1 "), "{head}");
        let head = head.to_ascii_lowercase();
        assert!(head.contains("apikey: k-1234"), "{head}");
        assert!(
            head.contains(&format!("user-agent: bureau/{}", env!("CARGO_PKG_VERSION"))),
            "{head}"
        );
    }

    #[tokio::test]
    async fn statuses_are_errors_and_the_cap_holds_with_or_without_a_length() {
        for (line, status) in [
            ("401 Unauthorized", 401),
            ("404 Not Found", 404),
            ("429 Too Many Requests", 429),
        ] {
            let (port, _) = serve(http(line, "some text")).await;
            let url = format!("http://127.0.0.1:{port}/x");
            let got = ask(&exchange(), &url, &[], 100, LONG).await;
            assert_eq!(got, Err(WebError::Status(status)));
        }
        let without_length = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{}",
            "y".repeat(5000)
        );
        for reply in [
            http("200 OK", &"x".repeat(5000)),
            without_length.into_bytes(),
        ] {
            let (port, _) = serve(reply).await;
            let url = format!("http://127.0.0.1:{port}/x");
            let got = ask(&exchange(), &url, &[], 1024, LONG).await;
            assert_eq!(got, Err(WebError::Failed("reply is over 1 KB".into())));
        }
    }

    #[tokio::test]
    async fn one_deadline_covers_a_server_that_never_finishes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            // Read first: an answer that arrives before its request is another error.
            let _ = s.read(&mut [0u8; 8192]).await;
            let _ = s
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc")
                .await;
            std::future::pending::<()>().await;
        });
        let url = format!("http://127.0.0.1:{port}/x");
        let started = std::time::Instant::now();
        let got = ask(&exchange(), &url, &[], 1000, Duration::from_millis(300)).await;
        assert_eq!(got, Err(WebError::Failed("127.0.0.1 timed out".into())));
        assert!(started.elapsed() < LONG);
    }

    #[tokio::test]
    async fn a_post_sends_its_body_and_the_reply_brings_its_headers_back() {
        let reply = b"HTTP/1.1 200 OK\r\nETag: \"abc\"\r\nX-RateLimit-Remaining: 41\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
        let (port, heads) = serve(reply.to_vec()).await;
        let got = send(
            Method::Post,
            format!("http://127.0.0.1:{port}/graphql"),
            &[("content-type", "application/json")],
            Some(b"{\"query\":\"q\"}"),
        )
        .await;
        assert_eq!(got.status, 200);
        assert_eq!(got.body, b"ok");
        assert_eq!(got.header("etag"), Some("\"abc\""));
        assert_eq!(got.header("x-ratelimit-remaining"), Some("41"));
        let head = heads.lock().unwrap()[0].clone();
        assert!(head.starts_with("POST /graphql "), "{head}");
        assert!(head.ends_with("{\"query\":\"q\"}"), "{head}");
    }

    /// 304, 401 and 429 are answers the caller acts on; their headers come back and no body is read.
    #[tokio::test]
    async fn every_status_is_a_reply_with_its_headers_and_no_body() {
        for (status, line) in [
            (304, "304 Not Modified"),
            (401, "401 Unauthorized"),
            (429, "429 Too Many Requests"),
        ] {
            let raw = format!(
                "HTTP/1.1 {line}\r\nRetry-After: 30\r\nContent-Length: 9\r\nConnection: close\r\n\r\nsome text"
            );
            let (port, _) = serve(raw.into_bytes()).await;
            let url = format!("http://127.0.0.1:{port}/x");
            let got = send(Method::Get, url, &[], None).await;
            assert_eq!(got.status, status);
            assert_eq!(got.header("retry-after"), Some("30"));
            assert!(got.body.is_empty(), "{status}: no body for a non-2xx");
        }
    }

    /// The lights' scene fetcher is a plain thread, with no runtime of its own: the exchange runs
    /// on the runtime it was made on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_plain_thread_uses_the_runtime_it_was_made_on() {
        let (port, heads) = serve(http("200 OK", "hello")).await;
        let exchange = exchange(); // made here, on the runtime
        let url = format!("http://127.0.0.1:{port}/x");
        let thread = std::thread::spawn(move || {
            assert!(
                tokio::runtime::Handle::try_current().is_err(),
                "this thread has no runtime"
            );
            exchange.ask(&WebRequest::get(&url, &[], 100, LONG))
        });
        let reply = tokio::task::spawn_blocking(move || thread.join().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!((reply.status, reply.body.as_slice()), (200, &b"hello"[..]));
        assert_eq!(heads.lock().unwrap().len(), 1);
    }

    /// Made and asked with no runtime anywhere: an error, not a panic.
    #[test]
    fn without_a_runtime_it_says_so_instead_of_panicking() {
        let got = exchange().ask(&WebRequest::get("http://127.0.0.1:1/x", &[], 100, LONG));
        assert_eq!(
            got,
            Err(WebError::Failed(
                "no async runtime to run the request on".into()
            ))
        );
    }

    #[test]
    fn the_ring_provider_is_the_one_in_use() {
        let _ = exchange();
        let provider =
            rustls::crypto::CryptoProvider::get_default().expect("a provider is installed");
        // ring's suites, not another backend's: the system-roots path verifies with this one.
        let ring = bureau_core::tls::provider();
        assert_eq!(provider.cipher_suites.len(), ring.cipher_suites.len());
        assert_eq!(
            provider.cipher_suites[0].suite(),
            ring.cipher_suites[0].suite()
        );
    }
}
