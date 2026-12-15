//! The door to the calendar feeds of `[countdowns] urls`: a
//! `bureau_providers::web::WebGet` over reqwest.
//!
//! A calendar feed is an address the person copied from their calendar, on any host, so unlike
//! the services' door (`web_http.rs`) this one is not limited to a list of hosts. What is held:
//! http(s) only (a `file:` or `ftp:` address is never read), TLS verified against the system's
//! roots, at most five redirects, every hop http(s) and never from https down to http, no
//! redirect from a public calendar to an address inside this network (below), no `Referer`, the reply capped, one deadline for the whole exchange, **no credential of ours
//! sent** (the address itself is the secret: it is never logged, and an error text carries the
//! host only). Like the other internet sources, the system's proxy is honoured.
//!
//! Redirects are followed by hand. As in the uptime door, each hop is judged by the addresses its
//! host resolves to, and the connection goes only to those. The address the person typed may be
//! on their own network (a Nextcloud at home), and may then redirect inside it; a public one may
//! not send us there. Behind a system proxy the proxy looks the name up again, so there the
//! check holds only as far as both get the same answer.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bureau_providers::web::{WebError, WebGet, WebRequest};
use reqwest::redirect::Policy;
use url::{Host, Url};

use crate::http_exchange::HttpExchange;
use crate::uptime_http::{Door, SystemResolver, addresses, internal_ip};

const MAX_REDIRECTS: usize = 5;

pub struct HttpCalendar {
    /// For an address with no name to pin (an IP literal, or a name only the proxy knows).
    exchange: HttpExchange,
    door: Door,
}

/// The address the person gave, as it was found at the first hop.
struct Given {
    host: String,
    addrs: Vec<IpAddr>,
    /// Every address of it is inside this network: a calendar at home.
    home: bool,
}

/// An http(s) address with a host.
fn permitted(url: &str) -> Option<Url> {
    Url::parse(url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
}

/// Whether what a redirect names may be asked at all, whatever it resolves to.
fn hop_permitted(from: &Url, to: &Url) -> bool {
    permitted(to.as_str()).is_some() && !(from.scheme() == "https" && to.scheme() == "http")
}

impl HttpCalendar {
    /// Fails (with a text that carries no address) if the HTTP client can't be built.
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            exchange: HttpExchange::new(Policy::none())?,
            door: Door {
                resolver: Arc::new(SystemResolver),
                internal: internal_ip,
            },
        })
    }

    /// The exchange for this hop. `given` is None for the first one, which fills it.
    fn hop(
        &self,
        url: &Url,
        given: &mut Option<Given>,
        left: Duration,
    ) -> Result<HttpExchange, WebError> {
        let host = url.host_str().unwrap_or("the calendar").to_owned();
        let found = || -> Result<Vec<IpAddr>, WebError> {
            let runtime = tokio::runtime::Handle::try_current()
                .map_err(|_| WebError::Failed("no async runtime to run the request on".into()))?;
            Ok(runtime
                .block_on(async { tokio::time::timeout(left, addresses(&self.door, url)).await })
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default())
        };
        let addrs = match given {
            // The person's own host, again: the addresses it had, not a new answer. That lets a
            // home server with both a home and a public address redirect to itself, and stops a
            // public name that changes its answer between two hops.
            Some(g) if g.host == host => g.addrs.clone(),
            Some(g) => {
                let addrs = found()?;
                if addrs.is_empty() {
                    return Err(WebError::Failed(format!("couldn't find {host}")));
                }
                if !g.home && addrs.iter().any(|ip| (self.door.internal)(*ip)) {
                    return Err(WebError::Failed(
                        "the calendar redirected to an address inside this network".into(),
                    ));
                }
                addrs
            }
            None => {
                let addrs = found()?;
                *given = Some(Given {
                    host,
                    home: !addrs.is_empty() && addrs.iter().all(|ip| (self.door.internal)(*ip)),
                    addrs: addrs.clone(),
                });
                addrs
            }
        };
        match url.host() {
            Some(Host::Domain(name)) if !addrs.is_empty() => {
                let port = url.port_or_known_default().unwrap_or(443);
                let addrs: Vec<SocketAddr> =
                    addrs.iter().map(|ip| SocketAddr::new(*ip, port)).collect();
                HttpExchange::pinned(name, &addrs).map_err(WebError::Failed)
            }
            _ => Ok(self.exchange.clone()),
        }
    }
}

impl WebGet for HttpCalendar {
    /// Called from a worker thread that the feed runner made with `spawn_blocking`, never from
    /// async code. Any `headers` go to the address given only, not to where it redirects (the
    /// countdowns send none).
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, WebError> {
        let Some(mut current) = permitted(url) else {
            return Err(WebError::Failed(
                "refusing to fetch that address: not http or https".into(),
            ));
        };
        let who = current.host_str().unwrap_or("the calendar").to_owned();
        let strayed = || {
            WebError::Failed(format!(
                "{who} redirected to somewhere that is not allowed, or too many times"
            ))
        };
        let until = Instant::now() + timeout;
        let left = || until.saturating_duration_since(Instant::now());
        let mut given = None;
        let mut headers = headers;
        for _ in 0..=MAX_REDIRECTS {
            let exchange = self.hop(&current, &mut given, left())?;
            let reply = exchange.ask(&WebRequest::get(
                current.as_str(),
                headers,
                max_bytes,
                left(),
            ))?;
            let to = reply
                .header("location")
                .filter(|_| matches!(reply.status, 301 | 302 | 303 | 307 | 308));
            let Some(to) = to else {
                return reply.into_body();
            };
            current = current
                .join(to)
                .ok()
                .filter(|to| hop_permitted(&current, to))
                .ok_or_else(strayed)?;
            headers = &[];
        }
        Err(strayed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uptime_http::{Lookup, Resolve};
    use std::collections::HashMap;
    use std::sync::Mutex;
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
        assert_eq!(
            e,
            "127.0.0.1 redirected to somewhere that is not allowed, or too many times"
        );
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
            assert!(permitted(url).is_none(), "{url}");
        }
        for url in [
            "https://calendar.google.com/calendar/ical/x/private-abc/basic.ics",
            "http://192.168.1.5:8080/cal.ics",
        ] {
            assert!(permitted(url).is_some(), "{url}");
        }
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
    fn a_redirect_never_leaves_the_web_or_goes_down_to_http() {
        let hop = |from: &str, to: &str| hop_permitted(&u(from), &u(to));
        assert!(hop("https://a.example/a.ics", "https://b.example/b.ics"));
        assert!(hop("http://a.example/", "http://b.example/"));
        assert!(hop("http://a.example/", "https://b.example/"));
        assert!(!hop("https://a.example/a.ics", "http://a.example/a.ics"));
        assert!(!hop("https://a.example/a.ics", "ftp://a.example/a.ics"));
        assert!(!hop("https://a.example/a.ics", "file:///etc/passwd"));
    }

    /// Names by table; each lookup of a name takes the next of its answers (the last repeats).
    struct Names(Mutex<HashMap<&'static str, Vec<&'static str>>>);

    impl Resolve for Names {
        fn lookup<'a>(&'a self, host: &'a str, _port: u16) -> Lookup<'a> {
            let mut names = self.0.lock().unwrap();
            let found = names.get_mut(host).map(|a| match a.len() {
                1 => a[0],
                _ => a.remove(0),
            });
            let found: Vec<IpAddr> = found
                .unwrap_or_default()
                .split_whitespace()
                .map(|a| a.parse().unwrap())
                .collect();
            Box::pin(async move { Ok(found) })
        }
    }

    /// Reads `url` where 127.0.0.2 stands for a public address and every other internal address
    /// is what it is.
    async fn read(names: &[(&'static str, &[&'static str])], url: String) -> Result<(), String> {
        let names = names.iter().map(|(n, a)| (*n, a.to_vec())).collect();
        tokio::task::spawn_blocking(move || {
            let mut door = HttpCalendar::new().unwrap();
            door.door = Door {
                resolver: Arc::new(Names(Mutex::new(names))),
                internal: |ip| ip.to_string() != "127.0.0.2" && internal_ip(ip),
            };
            door.get(&url, &[], 1000, Duration::from_secs(5))
                .map(drop)
                .map_err(|e| e.to_string())
        })
        .await
        .unwrap()
    }

    /// A server on every loopback address: `/to/<address>` redirects there.
    async fn anywhere() -> (u16, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        let counted = count.clone();
        let listener = TcpListener::bind("0.0.0.0:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                counted.fetch_add(1, Ordering::SeqCst);
                let mut buf = vec![0u8; 8192];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                let reply = match path.strip_prefix("/to/") {
                    Some(host) => format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{host}:{port}/ok\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    ),
                    None => "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                        .to_string(),
                };
                let _ = s.write_all(reply.as_bytes()).await;
                let _ = s.shutdown().await;
            }
        });
        (port, count)
    }

    #[tokio::test]
    async fn a_public_calendar_may_not_lead_inside_the_network_whatever_the_name() {
        let names: &[(&str, &[&str])] = &[
            ("public.example", &["127.0.0.2"]),
            ("other.example", &["127.0.0.2"]),
            ("router.example", &["127.0.0.1"]),
            ("mixed.example", &["127.0.0.2 192.168.1.1"]),
        ];
        let (port, count) = anywhere().await;
        let from = |to: &str| format!("http://public.example:{port}/to/{to}");
        assert_eq!(read(names, from("other.example")).await, Ok(()));
        for inside in ["router.example", "mixed.example", "127.0.0.1", "[::1]"] {
            count.store(0, Ordering::SeqCst);
            assert_eq!(
                read(names, from(inside)).await,
                Err("the calendar redirected to an address inside this network".into()),
                "{inside}"
            );
            assert_eq!(count.load(Ordering::SeqCst), 1, "{inside} was not asked");
        }
        assert!(read(names, from("nowhere.example")).await.is_err());
    }

    #[tokio::test]
    async fn a_calendar_at_home_works_and_may_redirect_at_home() {
        let names: &[(&str, &[&str])] = &[
            ("nextcloud.lan", &["127.0.0.1"]),
            ("cloud.lan", &["127.0.0.1"]),
            // a home server that also has a public address
            ("both.example", &["127.0.0.1 127.0.0.2"]),
        ];
        let (port, _) = anywhere().await;
        for url in [
            "nextcloud.lan/ok",
            "nextcloud.lan/to/cloud.lan",
            "127.0.0.1/to/127.0.0.1",
            "both.example/to/both.example",
        ] {
            let url = url.replacen('/', &format!(":{port}/"), 1);
            assert_eq!(read(names, format!("http://{url}")).await, Ok(()), "{url}");
        }
    }

    #[tokio::test]
    async fn a_public_name_that_changes_its_answer_is_asked_where_it_was() {
        // The second answer is a port nobody listens on at that address: only the first works.
        let names: &[(&str, &[&str])] = &[("public.example", &["127.0.0.2", "192.168.255.254"])];
        let (port, count) = anywhere().await;
        let url = format!("http://public.example:{port}/to/public.example");
        assert_eq!(read(names, url).await, Ok(()));
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }
}
