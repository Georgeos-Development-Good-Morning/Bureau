//! The door to GitHub's releases (releases.py `http_get`): `web::WebGet` over reqwest.
//!
//! Unlike the board, GitHub is on the internet, so the system's proxy is honoured. What is held
//! the same: https only, GitHub's hosts only (also after a redirect), TLS verified against the
//! system's roots, the reply capped, one deadline for the whole exchange, and the token sent to
//! api.github.com only (and dropped on any redirect to another host).

use std::time::Duration;

use bureau_core::releases;
use bureau_core::web::{WebError, WebGet};
use reqwest::redirect::Policy;

const USER_AGENT: &str = concat!("bureau/", env!("CARGO_PKG_VERSION"));
const MAX_REDIRECTS: usize = 5;

/// The HTTP client type, for the other web services' door (`web_http.rs`), which builds its
/// client with `build_client` below instead of making one of its own.
pub(crate) type HttpClient = reqwest::Client;

pub struct GithubHttp {
    client: reqwest::Client,
    /// The runtime this door was made on, for a caller on a plain thread of no runtime's own.
    runtime: Option<tokio::runtime::Handle>,
}

fn redirect_allowed(url: &reqwest::Url, hops: usize) -> bool {
    hops <= MAX_REDIRECTS && releases::allowed_redirect(url.as_str())
}

/// The client with `policy` for redirects. If it can't be built there is no client: never a
/// default one (which would follow any redirect, anywhere).
pub(crate) fn build_client(policy: Policy) -> Result<reqwest::Client, reqwest::Error> {
    base_builder(policy).build()
}

/// A client for one hop of a check that judged addresses itself (`uptime_http.rs`): it never
/// follows a redirect, ignores the system's proxy (a proxy would look the name up again), and
/// reaches `domain` only at `addrs`, the addresses that were checked (`domain` is None for an IP
/// literal, which needs no lookup). The URL keeps its name, so TLS still verifies that name.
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

fn github_only_policy() -> Policy {
    Policy::custom(|attempt| {
        if redirect_allowed(attempt.url(), attempt.previous().len()) {
            attempt.follow()
        } else {
            attempt.error("redirected to a host that isn't GitHub's")
        }
    })
}

impl GithubHttp {
    /// Fails (with a text that carries no address) if the HTTP client can't be built.
    pub fn new() -> Result<Self, String> {
        let client = build_client(github_only_policy())
            .map_err(|e| format!("couldn't set up the HTTPS client: {}", e.without_url()))?;
        Ok(Self {
            client,
            runtime: tokio::runtime::Handle::try_current().ok(),
        })
    }

    /// The door as the release checks take it (`web::Web`): `bureau check-update`,
    /// `bureau self-update` and the tray's update check.
    pub fn web() -> Result<bureau_core::web::Web, String> {
        Self::new().map(|g| std::sync::Arc::new(g) as bureau_core::web::Web)
    }
}

fn failed(e: reqwest::Error) -> WebError {
    let e = e.without_url(); // nothing in an error text should carry an address or a token
    WebError::Failed(if e.is_timeout() {
        "GitHub timed out".into()
    } else if e.is_redirect() {
        "redirected to a host that isn't GitHub's".into()
    } else if e.is_connect() {
        "couldn't reach GitHub".into()
    } else if e.is_body() || e.is_decode() {
        "GitHub sent an incomplete response".into()
    } else {
        format!(
            "couldn't talk to GitHub ({})",
            bureau_core::text::printable(&e.to_string(), 120)
        )
    })
}

/// The exchange itself, with no check of where `url` is (`get` does that first; a test points
/// this at a server of its own).
async fn fetch(
    client: &reqwest::Client,
    url: &str,
    headers: &[(&str, &str)],
    max_bytes: usize,
    timeout: Duration,
) -> Result<Vec<u8>, WebError> {
    let exchange = async {
        let mut request = client.get(url);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut reply = request.send().await.map_err(failed)?;
        if !reply.status().is_success() {
            return Err(WebError::Status(reply.status().as_u16()));
        }
        let over = || WebError::Failed(format!("reply is over {} KB", max_bytes / 1024));
        if reply.content_length().is_some_and(|n| n > max_bytes as u64) {
            return Err(over());
        }
        let mut body = Vec::new();
        while let Some(chunk) = reply.chunk().await.map_err(failed)? {
            body.extend_from_slice(&chunk);
            if body.len() > max_bytes {
                return Err(over());
            }
        }
        Ok(body)
    };
    tokio::time::timeout(timeout, exchange)
        .await
        .map_err(|_| WebError::Failed("GitHub timed out".into()))?
}

/// The token goes to the API and nowhere else.
fn visible_headers<'a>(url: &str, headers: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let to_api = releases::is_api_url(url);
    headers
        .iter()
        .filter(|(name, _)| to_api || !name.eq_ignore_ascii_case("authorization"))
        .cloned()
        .collect()
}

impl WebGet for GithubHttp {
    /// Blocking: called from a worker thread (the release checks go through `web::get_async`),
    /// never from async code.
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, WebError> {
        if !releases::allowed_start(url) {
            return Err(WebError::Failed(
                "refusing to fetch that address: not GitHub".into(),
            ));
        }
        let kept = visible_headers(url, headers);
        let runtime = tokio::runtime::Handle::try_current()
            .ok()
            .or_else(|| self.runtime.clone())
            .ok_or_else(|| WebError::Failed("no async runtime to run the request on".into()))?;
        runtime.block_on(fetch(&self.client, url, &kept, max_bytes, timeout))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// A server that answers every request with `reply` (raw bytes) and records each request head.
    async fn serve(reply: Vec<u8>) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let heads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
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

    fn client() -> GithubHttp {
        GithubHttp::new().unwrap()
    }

    #[tokio::test]
    async fn a_reply_comes_back_whole_with_our_headers() {
        let (port, heads) = serve(http("200 OK", "hello")).await;
        let url = format!("http://127.0.0.1:{port}/x");
        let got = fetch(
            &client().client,
            &url,
            &[("Accept", "text/plain")],
            100,
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(got, Ok(b"hello".to_vec()));
        let head = heads.lock().unwrap()[0].to_ascii_lowercase();
        assert!(
            head.contains("accept: text/plain")
                && head.contains(&format!("user-agent: bureau/{}", env!("CARGO_PKG_VERSION"))),
            "{head}"
        );
    }

    #[tokio::test]
    async fn statuses_and_oversized_replies_are_errors() {
        let (port, _) = serve(http("404 Not Found", "")).await;
        let url = format!("http://127.0.0.1:{port}/x");
        assert_eq!(
            fetch(&client().client, &url, &[], 100, Duration::from_secs(5)).await,
            Err(WebError::Status(404))
        );
        let (port, _) = serve(http("200 OK", &"x".repeat(5000))).await;
        let url = format!("http://127.0.0.1:{port}/x");
        let e = fetch(&client().client, &url, &[], 1024, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(
            matches!(&e, WebError::Failed(m) if m.contains("over 1 KB")),
            "{e:?}"
        );
        // No Content-Length: the cap still holds while reading.
        let raw = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{}",
            "y".repeat(5000)
        )
        .into_bytes();
        let (port, _) = serve(raw).await;
        let url = format!("http://127.0.0.1:{port}/x");
        let e = fetch(&client().client, &url, &[], 1024, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(
            matches!(&e, WebError::Failed(m) if m.contains("over 1 KB")),
            "{e:?}"
        );
    }

    #[tokio::test]
    async fn a_body_that_stops_short_is_an_error_not_a_smaller_file() {
        let raw =
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nonly a little"
                .to_vec();
        let (port, _) = serve(raw).await;
        let url = format!("http://127.0.0.1:{port}/x");
        let e = fetch(&client().client, &url, &[], 1000, Duration::from_secs(5))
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
        let e = fetch(
            &client().client,
            &url,
            &[],
            1000,
            Duration::from_millis(300),
        )
        .await
        .unwrap_err();
        assert_eq!(e, WebError::Failed("GitHub timed out".into()));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn only_githubs_https_hosts_are_ever_asked() {
        let g = GithubHttp::new().unwrap();
        for url in [
            "http://api.github.com/x",
            "https://example.com/x",
            "https://github.com.evil.example/x",
            "http://127.0.0.1:1/x",
        ] {
            let e = g.get(url, &[], 10, Duration::from_secs(1)).unwrap_err();
            assert!(
                matches!(&e, WebError::Failed(m) if m.contains("not GitHub")),
                "{url}: {e:?}"
            );
        }
    }

    #[test]
    fn the_ring_provider_is_the_one_in_use() {
        let _ = GithubHttp::new().unwrap();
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

    #[test]
    fn redirects_stay_on_githubs_hosts_and_are_few() {
        let ok = |u: &str, hops| redirect_allowed(&reqwest::Url::parse(u).unwrap(), hops);
        assert!(ok("https://objects.githubusercontent.com/x", 1));
        assert!(ok("https://github.com/x", 5));
        assert!(!ok("https://github.com/x", 6));
        assert!(!ok("https://evil.example/x", 0));
        assert!(!ok("http://github.com/x", 0));
        assert!(!ok("https://githubusercontent.com.evil.example/x", 0));
    }

    #[test]
    fn the_token_is_dropped_for_every_host_but_the_api() {
        let headers = [
            ("Authorization", "Bearer t"),
            ("authorization", "Bearer u"),
            ("Accept", "a"),
        ];
        let names = |url: &str| {
            visible_headers(url, &headers)
                .into_iter()
                .map(|(n, _)| n)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names("https://api.github.com/repos/o/r/releases"),
            ["Authorization", "authorization", "Accept"]
        );
        assert_eq!(
            names("https://github.com/o/r/releases/download/v1/x.bin"),
            ["Accept"]
        );
        assert_eq!(names("https://objects.githubusercontent.com/x"), ["Accept"]);
    }

    /// A server that answers every request with a redirect to `to`, recording each request head.
    async fn redirecting_to(to: String) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        serve(
            format!(
                "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .into_bytes(),
        )
        .await
    }

    fn token_headers() -> Vec<(&'static str, &'static str)> {
        vec![("Authorization", "Bearer SECRET-TOKEN")]
    }

    /// The real client refuses to follow a redirect to a host that isn't GitHub's, so the second
    /// server (another host as far as the client can tell: another port on loopback) is never
    /// asked at all, and the token goes nowhere.
    #[tokio::test]
    async fn a_redirect_off_github_is_refused_and_the_other_server_sees_nothing() {
        let (b_port, b_heads) = serve(http("200 OK", "elsewhere")).await;
        let (a_port, a_heads) = redirecting_to(format!("http://127.0.0.1:{b_port}/x")).await;
        let url = format!("http://127.0.0.1:{a_port}/start");
        let e = fetch(
            &client().client,
            &url,
            &token_headers(),
            100,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(&e, WebError::Failed(m) if m.contains("isn't GitHub")),
            "{e:?}"
        );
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

    /// The host guard keeps loopback out of the real policy, so this is the level below it: the
    /// same client builder, with a policy that does follow loopback redirects. The token the
    /// caller attached reaches the first server and is not carried to the other one (reqwest drops
    /// `Authorization` when a redirect changes the host or port). `get` never attaches it to
    /// anything but api.github.com in the first place (`visible_headers`).
    #[tokio::test]
    async fn the_token_does_not_follow_a_redirect_to_another_server() {
        let follow_loopback = Policy::custom(|attempt| attempt.follow());
        let client = build_client(follow_loopback).unwrap();
        let (b_port, b_heads) = serve(http("200 OK", "elsewhere")).await;
        let (a_port, a_heads) = redirecting_to(format!("http://127.0.0.1:{b_port}/x")).await;
        let url = format!("http://127.0.0.1:{a_port}/start");
        let got = fetch(&client, &url, &token_headers(), 100, Duration::from_secs(5)).await;
        assert_eq!(got, Ok(b"elsewhere".to_vec()), "the redirect was followed");
        let (a, b) = (
            a_heads.lock().unwrap()[0].to_ascii_lowercase(),
            b_heads.lock().unwrap()[0].to_ascii_lowercase(),
        );
        assert!(a.contains("authorization: bearer secret-token"), "{a}");
        assert!(
            !b.contains("authorization") && !b.contains("secret-token"),
            "{b}"
        );
        assert!(!b.contains("referer"), "no Referer on the second hop: {b}");
    }
}
