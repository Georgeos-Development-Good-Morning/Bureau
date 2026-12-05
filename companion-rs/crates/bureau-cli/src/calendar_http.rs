//! The door to the calendar feeds of `[countdowns] urls` (countdowns.py `_get`): a
//! `bureau_providers::web::WebGet` over reqwest.
//!
//! A calendar feed is an address the person copied from their calendar, on any host, so unlike
//! the services' door (`web_http.rs`) this one is not limited to a list of hosts. What is held:
//! http(s) only (a `file:` or `ftp:` address is never read), TLS verified against the system's
//! roots, at most five redirects, every hop http(s) and never from https down to http, no
//! `Referer`, the reply capped, one deadline for the whole exchange, **no credential of ours
//! sent** (the address itself is the secret: it is never logged, and an error text carries the
//! host only). Like the other internet sources, the system's proxy is honoured.

use std::net::IpAddr;
use std::time::Duration;

use bureau_providers::web::{Method, WebError, WebGet, WebRequest};
use reqwest::redirect::Policy;
use url::{Host, Url};

use crate::github_http::{HttpClient, build_client};
use crate::uptime_http::internal_ip;
use crate::web_http::fetch_reply;

/// net.py `_MAX_REDIRECTS`.
const MAX_REDIRECTS: usize = 5;

pub struct HttpCalendar {
    client: HttpClient,
}

/// Whether a redirect hop is refused, and why. `previous` is every address asked so far, the
/// original first. A hop is refused when: it is the sixth, it leaves http(s), it goes from https
/// down to http, or it leads to this computer or its own network (`localhost`, an IP literal that
/// is internal) when the address the person gave was not itself inside the network (a public
/// calendar must not send us to the router). A name that merely resolves to an internal address
/// is not caught here: interim, see the uptime door's resolver for the full check.
pub(crate) fn hop_refused(previous: &[Url], next: &Url) -> Option<&'static str> {
    if previous.len() > MAX_REDIRECTS {
        Some("too many redirects")
    } else if !matches!(next.scheme(), "http" | "https") {
        Some("redirected to something that is not a web address")
    } else if next.scheme() == "http" && previous.last().is_some_and(|u| u.scheme() == "https") {
        Some("redirected from https to http")
    } else if internal(next) && !previous.first().is_some_and(internal) {
        Some("redirected to an address inside this network")
    } else {
        None
    }
}

/// `localhost` (and `*.localhost`) or an internal IP literal, as the uptime door judges one.
fn internal(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            name == "localhost" || name.ends_with(".localhost")
        }
        Some(Host::Ipv4(ip)) => internal_ip(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => internal_ip(IpAddr::V6(ip)),
        None => false,
    }
}

fn policy() -> Policy {
    Policy::custom(
        |attempt| match hop_refused(attempt.previous(), attempt.url()) {
            Some(why) => attempt.error(why),
            None => attempt.follow(),
        },
    )
}

/// An http(s) address with a host.
fn permitted(url: &str) -> bool {
    reqwest::Url::parse(url)
        .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
}

impl HttpCalendar {
    /// Fails (with a text that carries no address) if the HTTP client can't be built.
    pub fn new() -> Result<Self, String> {
        Self::with_policy(policy())
    }

    fn with_policy(policy: Policy) -> Result<Self, String> {
        let client = build_client(policy)
            .map_err(|e| format!("couldn't set up the HTTPS client: {}", e.without_url()))?;
        Ok(Self { client })
    }
}

impl WebGet for HttpCalendar {
    /// Called from a worker thread that the feed runner made with `spawn_blocking`, never from
    /// async code. Any `headers` are sent as given (the countdowns send none).
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, WebError> {
        if !permitted(url) {
            return Err(WebError::Failed(
                "refusing to fetch that address: not http or https".into(),
            ));
        }
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| WebError::Failed("no async runtime to run the request on".into()))?;
        let request = WebRequest {
            method: Method::Get,
            url,
            headers,
            body: None,
            max_bytes,
            timeout,
        };
        let reply = runtime.block_on(fetch_reply(&self.client, &request))?;
        if (200..300).contains(&reply.status) {
            Ok(reply.body)
        } else {
            Err(WebError::Status(reply.status))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// A server that answers by path: `/ok` a calendar, `/go` a redirect to `/ok`, `/loop` a
    /// redirect to itself, `/ftp` a redirect to an ftp address, `/big` a large body.
    async fn serve() -> (u16, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        let counted = count.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                counted.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let redirect = |to: &str| {
                        format!(
                            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                    };
                    let reply = match path.as_str() {
                        "/go" => redirect("/ok"),
                        "/loop" => redirect("/loop"),
                        "/ftp" => redirect("ftp://example.com/x.ics"),
                        "/big" => {
                            let body = "x".repeat(5000);
                            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                        }
                        "/gone" => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                        _ => "HTTP/1.1 200 OK\r\nContent-Length: 17\r\nConnection: close\r\n\r\nBEGIN:VCALENDAR\r\n".to_string(),
                    };
                    let _ = s.write_all(reply.as_bytes()).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        (port, count)
    }

    async fn ask(path: &str, port: u16, max: usize) -> Result<Vec<u8>, WebError> {
        let url = format!("http://127.0.0.1:{port}{path}");
        tokio::task::spawn_blocking(move || {
            HttpCalendar::new()
                .unwrap()
                .get(&url, &[], max, Duration::from_secs(5))
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_feed_is_read_and_a_redirect_is_followed() {
        let (port, _) = serve().await;
        assert_eq!(
            ask("/ok", port, 1000).await.unwrap(),
            b"BEGIN:VCALENDAR\r\n"
        );
        assert_eq!(
            ask("/go", port, 1000).await.unwrap(),
            b"BEGIN:VCALENDAR\r\n"
        );
        assert_eq!(ask("/gone", port, 1000).await, Err(WebError::Status(404)));
    }

    #[tokio::test]
    async fn redirects_are_bounded_and_stay_on_the_web() {
        let (port, count) = serve().await;
        assert!(
            ask("/loop", port, 1000).await.is_err(),
            "five redirects at most"
        );
        assert_eq!(
            count.load(Ordering::SeqCst),
            6,
            "the address and five redirects, no more requests"
        );
        let e = ask("/ftp", port, 1000).await.unwrap_err().to_string();
        assert!(!e.contains("example.com/x.ics"), "{e}");
    }

    #[tokio::test]
    async fn a_reply_over_the_cap_is_refused() {
        let (port, _) = serve().await;
        assert!(ask("/big", port, 1000).await.is_err());
        assert_eq!(ask("/big", port, 10_000).await.unwrap().len(), 5000);
    }

    #[test]
    fn only_web_addresses_are_read() {
        for url in [
            "file:///etc/passwd",
            "ftp://example.com/x.ics",
            "webcal://example.com/x.ics",
            "https://",
            "not a url",
            "data:text/plain,BEGIN:VCALENDAR",
        ] {
            assert!(!permitted(url), "{url}");
        }
        assert!(permitted(
            "https://calendar.google.com/calendar/ical/x/private-abc/basic.ics"
        ));
        assert!(permitted("http://192.168.1.5:8080/cal.ics"));
        let e = HttpCalendar::new()
            .unwrap()
            .get("file:///etc/passwd", &[], 10, Duration::from_secs(1))
            .unwrap_err()
            .to_string();
        assert!(!e.contains("passwd"), "{e}");
    }

    #[tokio::test]
    async fn an_error_text_carries_no_path_or_key() {
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };
        let e = ask("/private-abc123/basic.ics?key=SECRET", port, 100)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            !e.contains("SECRET") && !e.contains("private-abc123"),
            "{e}"
        );
    }

    fn u(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn a_redirect_hop_is_judged_by_where_it_goes() {
        let public = [u("https://calendar.example/a.ics")];
        let hop = |prev: &[Url], next: &str| hop_refused(prev, &u(next));
        // ordinary hops
        assert_eq!(hop(&public, "https://other.example/b.ics"), None);
        assert_eq!(hop(&[u("http://a.example/")], "http://b.example/"), None);
        assert_eq!(hop(&[u("http://a.example/")], "https://b.example/"), None);
        // https down to http, and off the web
        assert_eq!(
            hop(&public, "http://calendar.example/a.ics"),
            Some("redirected from https to http")
        );
        assert!(hop(&public, "ftp://calendar.example/a.ics").is_some());
        assert!(hop(&public, "file:///etc/passwd").is_some());
        // the sixth hop
        let five: Vec<Url> = (0..5)
            .map(|i| u(&format!("https://h{i}.example/")))
            .collect();
        assert_eq!(hop(&five, "https://h5.example/"), None);
        let six: Vec<Url> = (0..6)
            .map(|i| u(&format!("https://h{i}.example/")))
            .collect();
        assert_eq!(hop(&six, "https://h6.example/"), Some("too many redirects"));
        // a public address may not send us inside this network
        for inside in [
            "https://localhost/a.ics",
            "https://LOCALHOST./a.ics",
            "https://cal.localhost/a.ics",
            "https://127.0.0.1/a.ics",
            "https://192.168.1.1/a.ics",
            "https://10.0.0.5:8443/a.ics",
            "https://[::1]/a.ics",
            "https://[::ffff:127.0.0.1]/a.ics",
        ] {
            assert_eq!(
                hop(&public, inside),
                Some("redirected to an address inside this network"),
                "{inside}"
            );
        }
        // an address that is itself inside the network may redirect inside it
        let home = [u("http://192.168.1.5:8080/cal.ics")];
        assert_eq!(hop(&home, "http://192.168.1.6/cal.ics"), None);
        assert_eq!(
            hop(&[u("http://localhost:1/x")], "http://127.0.0.1:1/y"),
            None
        );
    }
}
