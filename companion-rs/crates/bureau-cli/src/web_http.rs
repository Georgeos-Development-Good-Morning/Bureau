//! The door to the Transit app, STM, the GitHub API, LRCLIB and Govee's developer API (net.py
//! `http_get` / `http_request`, as the integrations use them): `bureau_providers::web::WebGet`
//! over reqwest.
//!
//! One door is made for one service (`Service`): it answers for that service's host alone, and
//! sends only the header that service takes (`apiKey` to Transit and STM, `Authorization` to
//! GitHub, `Govee-API-Key` to Govee), so a key made for one service can't be sent to another by
//! a mistake in the caller.
//!
//! Like GitHub, these are on the internet, so the system's proxy is honoured (Python's urllib
//! does the same; only the board is reached around it). What is held: https only, the
//! service's own host only, TLS verified against the system's roots, **no redirect is ever
//! followed** (the key travels in a header, and a redirect could carry it to another host), the
//! reply capped, one deadline for the whole exchange, and an error text that never carries the
//! address or a header. The client is built by `github_http::build_client`, the one builder
//! that can't fall back to a default client.

use std::time::Duration;

use bureau_providers::web::{Method, Service, WebError, WebGet, WebReply, WebRequest};
use reqwest::redirect::Policy;

use crate::github_http::{HttpClient, build_client};

pub struct HttpWeb {
    client: HttpClient,
    service: Service,
    /// The runtime this door was made on, for a caller on a plain thread of no runtime's own
    /// (the lights' scene fetcher).
    runtime: Option<tokio::runtime::Handle>,
}

impl HttpWeb {
    /// A door for `service`. Fails (with a text that carries no address) if the HTTP client
    /// can't be built.
    pub fn new(service: Service) -> Result<Self, String> {
        let client = build_client(Policy::none())
            .map_err(|e| format!("couldn't set up the HTTPS client: {}", e.without_url()))?;
        Ok(Self {
            client,
            service,
            runtime: tokio::runtime::Handle::try_current().ok(),
        })
    }

    /// The hosts `service` answers on: `transit::API`, `stm::STATUS_URL`/`TRIPS_URL`,
    /// `github::API`.
    fn hosts(service: Service) -> &'static [&'static str] {
        match service {
            Service::Transit => &["external.transitapp.com"],
            Service::Stm => &["api.stm.info"],
            Service::Github => &["api.github.com"],
            Service::Lrclib => &["lrclib.net"],
            Service::Govee => &["openapi.api.govee.com"],
        }
    }

    /// The header that carries `service`'s credential, and no other (None: it takes none).
    fn credential_header(service: Service) -> Option<&'static str> {
        match service {
            Service::Transit | Service::Stm => Some("apikey"),
            Service::Github => Some("authorization"),
            Service::Lrclib => None,
            Service::Govee => Some("govee-api-key"),
        }
    }

    /// Whether `url` is one of `service`'s own: https, its host, its port, no login in it.
    fn permitted(service: Service, url: &str) -> bool {
        let Ok(url) = reqwest::Url::parse(url) else {
            return false;
        };
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|h| Self::hosts(service).contains(&h))
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
    }

    /// Whether `request` may be sent at all: to this service's host, and with no credential
    /// header but the one this service takes (the Transit and STM key is never sent to GitHub,
    /// nor the GitHub token to either of them).
    pub(crate) fn allowed(service: Service, request: &WebRequest<'_>) -> bool {
        let own = Self::credential_header(service);
        Self::permitted(service, request.url)
            && request.headers.iter().all(|(name, _)| {
                let name = name.to_ascii_lowercase();
                !matches!(name.as_str(), "apikey" | "authorization" | "govee-api-key")
                    || Some(name.as_str()) == own
            })
    }

    /// The exchange on the runtime this thread belongs to, else the one the door was made on.
    /// Called from a worker thread (one the feed runner made with `spawn_blocking`, or a plain
    /// thread), never from async code.
    fn exchange(&self, request: &WebRequest<'_>) -> Result<WebReply, WebError> {
        let runtime = tokio::runtime::Handle::try_current()
            .ok()
            .or_else(|| self.runtime.clone())
            .ok_or_else(|| WebError::Failed("no async runtime to run the request on".into()))?;
        runtime.block_on(fetch_reply(&self.client, request))
    }
}

impl WebGet for HttpWeb {
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, WebError> {
        let request = WebRequest {
            method: Method::Get,
            url,
            headers,
            body: None,
            max_bytes,
            timeout,
        };
        let reply = self.call(&request)?;
        if (200..300).contains(&reply.status) {
            Ok(reply.body)
        } else {
            Err(WebError::Status(reply.status))
        }
    }

    fn call(&self, request: &WebRequest<'_>) -> Result<WebReply, WebError> {
        if !Self::allowed(self.service, request) {
            return Err(WebError::Failed(
                "refusing to fetch that address: not this service's".into(),
            ));
        }
        self.exchange(request)
    }
}

/// Says what went wrong without the address or any header.
fn failed(host: &str, e: reqwest::Error) -> WebError {
    let e = e.without_url(); // nothing in an error text should carry an address or a key
    WebError::Failed(if e.is_timeout() {
        format!("{host} timed out")
    } else if e.is_redirect() {
        format!("{host} redirected to somewhere that is not allowed, or too many times")
    } else if e.is_connect() {
        format!("couldn't reach {host}")
    } else if e.is_body() || e.is_decode() {
        format!("{host} sent an incomplete response")
    } else {
        format!(
            "couldn't talk to {host} ({})",
            bureau_core::text::printable(&e.to_string(), 120)
        )
    })
}

/// The exchange itself, with no check of where the request goes (`call` does that first; a test
/// points this at a server of its own). Every status is a reply; the body is read (and capped)
/// for a 2xx only, so an error status never costs a download.
pub(crate) async fn fetch_reply(
    client: &HttpClient,
    request: &WebRequest<'_>,
) -> Result<WebReply, WebError> {
    let (url, max_bytes) = (request.url, request.max_bytes);
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "the service".into());
    let exchange = async {
        let mut builder = match request.method {
            Method::Get => client.get(url),
            Method::Post => client.post(url),
        };
        for (name, value) in request.headers {
            builder = builder.header(*name, *value);
        }
        if let Some(body) = request.body {
            builder = builder.body(body.to_vec());
        }
        let mut reply = builder.send().await.map_err(|e| failed(&host, e))?;
        let status = reply.status().as_u16();
        let headers = reply
            .headers()
            .iter()
            .take(64)
            .filter_map(|(n, v)| Some((n.as_str().to_owned(), v.to_str().ok()?.to_owned())))
            .collect();
        let mut body = Vec::new();
        if reply.status().is_success() {
            let over = || WebError::Failed(format!("reply is over {} KB", max_bytes / 1024));
            if reply.content_length().is_some_and(|n| n > max_bytes as u64) {
                return Err(over());
            }
            while let Some(chunk) = reply.chunk().await.map_err(|e| failed(&host, e))? {
                body.extend_from_slice(&chunk);
                if body.len() > max_bytes {
                    return Err(over());
                }
            }
        }
        Ok(WebReply {
            status,
            headers,
            body,
        })
    };
    tokio::time::timeout(request.timeout, exchange)
        .await
        .map_err(|_| WebError::Failed(format!("{host} timed out")))?
}

/// `fetch_reply` as a GET that gives the body of a 2xx and an error for any other status.
#[cfg(test)]
async fn fetch(
    client: &HttpClient,
    url: &str,
    headers: &[(&str, &str)],
    max_bytes: usize,
    timeout: Duration,
) -> Result<Vec<u8>, WebError> {
    let request = WebRequest {
        method: Method::Get,
        url,
        headers,
        body: None,
        max_bytes,
        timeout,
    };
    let reply = fetch_reply(client, &request).await?;
    if (200..300).contains(&reply.status) {
        Ok(reply.body)
    } else {
        Err(WebError::Status(reply.status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    type Heads = Arc<Mutex<Vec<String>>>;

    /// A server that answers every request with `reply` (raw bytes) and records each request head.
    async fn serve(reply: Vec<u8>) -> (u16, Heads) {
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

    fn http(status: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn web() -> HttpWeb {
        HttpWeb::new(Service::Transit).unwrap()
    }

    #[tokio::test]
    async fn a_reply_comes_back_whole_with_our_headers() {
        let (port, heads) = serve(http("200 OK", "hello")).await;
        let url = format!("http://127.0.0.1:{port}/x?a=1");
        let got = fetch(
            &web().client,
            &url,
            &[("apiKey", "k-1234")],
            100,
            Duration::from_secs(5),
        )
        .await;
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
        let (port, _) = serve(http("401 Unauthorized", "")).await;
        let url = format!("http://127.0.0.1:{port}/x");
        let got = fetch(&web().client, &url, &[], 100, Duration::from_secs(5)).await;
        assert_eq!(got, Err(WebError::Status(401)));
        assert!(got.unwrap_err().is_rejection());
        let (port, _) = serve(http("429 Too Many Requests", "slow down")).await;
        let url = format!("http://127.0.0.1:{port}/x");
        assert_eq!(
            fetch(&web().client, &url, &[], 100, Duration::from_secs(5)).await,
            Err(WebError::Status(429))
        );

        let (port, _) = serve(http("200 OK", &"x".repeat(5000))).await;
        let url = format!("http://127.0.0.1:{port}/x");
        let e = fetch(&web().client, &url, &[], 1024, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(
            matches!(&e, WebError::Failed(m) if m.contains("over 1 KB")),
            "{e:?}"
        );
        let raw = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{}",
            "y".repeat(5000)
        )
        .into_bytes();
        let (port, _) = serve(raw).await;
        let url = format!("http://127.0.0.1:{port}/x");
        let e = fetch(&web().client, &url, &[], 1024, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(
            matches!(&e, WebError::Failed(m) if m.contains("over 1 KB")),
            "{e:?}"
        );
    }

    #[tokio::test]
    async fn a_body_that_stops_short_is_an_error_not_a_smaller_reply() {
        let raw =
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nonly a little"
                .to_vec();
        let (port, _) = serve(raw).await;
        let url = format!("http://127.0.0.1:{port}/x");
        let e = fetch(&web().client, &url, &[], 1000, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(e, WebError::Failed(_)), "{e:?}");
    }

    #[tokio::test]
    async fn one_deadline_covers_a_server_that_never_finishes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = s
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc")
                .await;
            std::future::pending::<()>().await;
        });
        let url = format!("http://127.0.0.1:{port}/x");
        let started = std::time::Instant::now();
        let e = fetch(&web().client, &url, &[], 1000, Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(
            matches!(&e, WebError::Failed(m) if m.contains("timed out")),
            "{e:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// A redirect is a refusal, whatever it points at: the key header is never carried anywhere,
    /// and the other server is never contacted.
    #[tokio::test]
    async fn a_redirect_is_never_followed_and_carries_no_key() {
        let (b_port, b_heads) = serve(http("200 OK", "elsewhere")).await;
        let to = format!("http://127.0.0.1:{b_port}/x");
        let (a_port, a_heads) = serve(
            format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .into_bytes(),
        )
        .await;
        let url = format!("http://127.0.0.1:{a_port}/start");
        let got = fetch(
            &web().client,
            &url,
            &[("apiKey", "SECRET-KEY")],
            100,
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(got, Err(WebError::Status(302)));
        assert_eq!(
            a_heads.lock().unwrap().len(),
            1,
            "the first server was asked"
        );
        assert!(
            b_heads.lock().unwrap().is_empty(),
            "the redirect target was never contacted"
        );
    }

    #[tokio::test]
    async fn an_error_text_has_neither_the_address_nor_the_key() {
        // Nothing listens here: the connection is refused.
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };
        let url = format!("http://127.0.0.1:{port}/path?apiKey=SECRET-IN-URL");
        let e = fetch(
            &web().client,
            &url,
            &[("apiKey", "SECRET-KEY")],
            100,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        let text = e.to_string();
        assert!(
            !text.contains("SECRET") && !text.contains("/path"),
            "{text}"
        );
    }

    const SERVICES: [(Service, &[&str]); 5] = [
        (
            Service::Transit,
            &[
                "https://external.transitapp.com/v4/public/stop_departures?global_stop_ids=STM%3A1",
                "https://external.transitapp.com/v3/public/nearby_stops",
            ],
        ),
        (
            Service::Stm,
            &[
                "https://api.stm.info/pub/od/gtfs-rt/ic/v2/tripUpdates",
                "https://api.stm.info/pub/od/i3/v2/messages/etatservice",
            ],
        ),
        (
            Service::Github,
            &[
                "https://api.github.com/graphql",
                "https://api.github.com/search/issues?per_page=1&q=is%3Aopen",
            ],
        ),
        (
            Service::Lrclib,
            &[
                "https://lrclib.net/api/get?artist_name=Band&track_name=Song",
                "https://lrclib.net/api/search?artist_name=Band&track_name=Song",
            ],
        ),
        (
            Service::Govee,
            &[
                "https://openapi.api.govee.com/router/api/v1/device/scenes",
                "https://openapi.api.govee.com/router/api/v1/device/control",
            ],
        ),
    ];

    #[test]
    fn a_door_asks_its_own_services_https_addresses_and_no_other_service() {
        for (service, own) in SERVICES {
            for ok in own {
                assert!(HttpWeb::permitted(service, ok), "{service:?} {ok}");
            }
            // Another service's address is as foreign as any other.
            for (other, theirs) in SERVICES {
                if other != service {
                    for url in theirs {
                        assert!(!HttpWeb::permitted(service, url), "{service:?} {url}");
                    }
                }
            }
            let host = HttpWeb::hosts(service)[0];
            for bad in [
                format!("http://{host}/x"),
                format!("https://{host}.evil.example/x"),
                format!("https://evil.example/{host}"),
                format!("https://user:pw@{host}/x"),
                format!("https://{host}:8443/x"),
                format!("https://{host}@evil.example/x"),
                format!("ftp://{host}/x"),
                "https://example.com/x".into(),
                "http://127.0.0.1:1/x".into(),
                "not a url".into(),
                String::new(),
            ] {
                assert!(!HttpWeb::permitted(service, &bad), "{service:?} {bad}");
            }
        }
    }

    /// The lights' scene fetcher is a plain thread, with no runtime of its own: the door runs the
    /// exchange on the runtime it was made on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_plain_thread_uses_the_runtime_the_door_was_made_on() {
        let (port, heads) = serve(http("200 OK", "hello")).await;
        let door = Arc::new(web()); // made here, on the runtime
        let url = format!("http://127.0.0.1:{port}/x");
        let thread = std::thread::spawn(move || {
            assert!(
                tokio::runtime::Handle::try_current().is_err(),
                "this thread has no runtime"
            );
            door.exchange(&get_request(&url, &[]))
        });
        let reply = tokio::task::spawn_blocking(move || thread.join().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!((reply.status, reply.body.as_slice()), (200, &b"hello"[..]));
        assert_eq!(heads.lock().unwrap().len(), 1);
    }

    /// A door made with no runtime, asked from a plain thread, has none to use: an error, not a
    /// panic.
    #[test]
    fn a_door_made_outside_any_runtime_says_so_from_a_plain_thread() {
        let door = web();
        let reply =
            std::thread::spawn(move || door.exchange(&get_request("http://127.0.0.1:1/x", &[])))
                .join()
                .unwrap();
        assert!(
            matches!(&reply, Err(WebError::Failed(m)) if m.contains("no async runtime")),
            "{reply:?}"
        );
    }

    #[tokio::test]
    async fn get_refuses_any_other_address_before_connecting() {
        let (port, heads) = serve(http("200 OK", "x")).await;
        let w = Arc::new(web());
        let url = format!("http://127.0.0.1:{port}/x");
        let e = tokio::task::spawn_blocking(move || w.get(&url, &[], 10, Duration::from_secs(1)))
            .await
            .unwrap()
            .unwrap_err();
        assert!(
            matches!(&e, WebError::Failed(m) if m.contains("not this service")),
            "{e:?}"
        );
        assert!(heads.lock().unwrap().is_empty(), "nothing was sent");
    }

    fn get_request<'a>(url: &'a str, headers: &'a [(&'a str, &'a str)]) -> WebRequest<'a> {
        WebRequest {
            method: Method::Get,
            url,
            headers,
            body: None,
            max_bytes: 100,
            timeout: Duration::from_secs(5),
        }
    }

    /// What the feed runner does: a blocking worker thread asks, the runtime does the work.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_blocking_worker_can_ask_through_the_runtime() {
        let (port, _) = serve(http("200 OK", "from the runtime")).await;
        let w = Arc::new(web());
        let url = format!("http://127.0.0.1:{port}/x");
        let got = tokio::task::spawn_blocking(move || w.exchange(&get_request(&url, &[])))
            .await
            .unwrap()
            .unwrap();
        assert_eq!((got.status, got.body), (200, b"from the runtime".to_vec()));
    }

    #[test]
    fn without_a_runtime_it_says_so_instead_of_panicking() {
        let e = web()
            .exchange(&get_request("http://127.0.0.1:1/x", &[]))
            .unwrap_err();
        assert!(matches!(e, WebError::Failed(m) if m.contains("runtime")));
    }

    #[tokio::test]
    async fn a_post_sends_its_body_and_the_reply_brings_its_headers_back() {
        let reply = b"HTTP/1.1 200 OK
ETag: \"abc\"
X-RateLimit-Remaining: 41
Content-Length: 2
Connection: close

ok"
        .to_vec();
        let (port, heads) = serve(reply).await;
        let url = format!("http://127.0.0.1:{port}/graphql");
        let request = WebRequest {
            method: Method::Post,
            body: Some(b"{\"query\":\"q\"}"),
            ..get_request(&url, &[("content-type", "application/json")])
        };
        let got = fetch_reply(&web().client, &request).await.unwrap();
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
                "HTTP/1.1 {line}
Retry-After: 30
Content-Length: 9
Connection: close

some text"
            )
            .into_bytes();
            let (port, _) = serve(raw).await;
            let url = format!("http://127.0.0.1:{port}/x");
            let got = fetch_reply(&web().client, &get_request(&url, &[]))
                .await
                .unwrap();
            assert_eq!(got.status, status);
            assert_eq!(got.header("retry-after"), Some("30"));
            assert!(got.body.is_empty(), "{status}: no body for a non-2xx");
        }
    }

    #[test]
    fn a_credential_goes_to_its_own_service_and_to_nothing_else() {
        let ask = |service, url, headers: &[(&str, &str)]| {
            HttpWeb::allowed(service, &get_request(url, headers))
        };
        let github = "https://api.github.com/graphql";
        let stm = "https://api.stm.info/pub/od/i3/v2/messages/etatservice";
        let transit = "https://external.transitapp.com/v4/public/x";
        let token = [("Authorization", "Bearer secret")];
        let key = [("apiKey", "k")];

        // The GitHub token: GitHub's door, GitHub's host.
        assert!(ask(Service::Github, github, &token));
        assert!(ask(Service::Github, github, &[("authorization", "x")]));
        assert!(!ask(Service::Stm, stm, &token));
        assert!(!ask(Service::Transit, transit, &token));
        assert!(!ask(
            Service::Github,
            "https://api.github.com.evil.example/graphql",
            &token
        ));
        assert!(!ask(
            Service::Github,
            "http://api.github.com/graphql",
            &token
        ));

        // The Transit and STM key: those doors and hosts, never GitHub's.
        assert!(ask(Service::Stm, stm, &key));
        assert!(ask(Service::Transit, transit, &key));
        assert!(ask(Service::Transit, transit, &[("APIKEY", "k")]));
        assert!(!ask(Service::Github, github, &key));
        assert!(!ask(Service::Github, github, &[("APIKEY", "k")]));
        // ...and not to the other one's host, whichever header names it.
        assert!(!ask(Service::Stm, transit, &key));
        assert!(!ask(Service::Transit, stm, &key));

        // LRCLIB takes no credential: its door sends none, and only to its own host.
        let lrclib = "https://lrclib.net/api/get?artist_name=Band";
        assert!(ask(Service::Lrclib, lrclib, &[("User-Agent", "u")]));
        assert!(!ask(Service::Lrclib, lrclib, &token));
        assert!(!ask(Service::Lrclib, lrclib, &key));
        assert!(!ask(Service::Lrclib, github, &[]));
        assert!(!ask(Service::Github, lrclib, &token));
        assert!(!ask(
            Service::Lrclib,
            "https://lrclib.net:8443/api/get",
            &[]
        ));

        // Govee's key: its own door and host, never any other's, and no other key to it.
        let govee = "https://openapi.api.govee.com/router/api/v1/device/scenes";
        let govee_key = [("Govee-API-Key", "g")];
        assert!(ask(Service::Govee, govee, &govee_key));
        assert!(ask(Service::Govee, govee, &[("govee-api-key", "g")]));
        assert!(ask(
            Service::Govee,
            govee,
            &[("Content-Type", "application/json")]
        ));
        assert!(!ask(Service::Govee, govee, &token));
        assert!(!ask(Service::Govee, govee, &key));
        assert!(!ask(Service::Github, github, &govee_key));
        assert!(!ask(Service::Transit, transit, &govee_key));
        assert!(!ask(Service::Stm, stm, &[("GOVEE-API-KEY", "g")]));
        assert!(!ask(Service::Lrclib, lrclib, &govee_key));
        assert!(!ask(Service::Govee, github, &govee_key));
        assert!(!ask(Service::Govee, lrclib, &[]));
        assert!(!ask(
            Service::Govee,
            "https://openapi.api.govee.com.evil.example/x",
            &govee_key
        ));

        // Headers that carry no credential are free.
        let plain = [("Accept", "a")];
        assert!(ask(Service::Github, github, &plain));
        assert!(ask(Service::Stm, stm, &[]));
    }
}
