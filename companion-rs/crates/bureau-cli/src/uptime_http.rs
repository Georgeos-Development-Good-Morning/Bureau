//! The door to the websites of the Agenda tab's uptime list (uptime.py `check`): a
//! `bureau_providers::uptime::Probe` over reqwest.
//!
//! These are the user's own sites, on any host, so unlike the services' door (`web_http.rs`) it
//! is not limited to a list of hosts; what is held instead: http(s) only, TLS verified against
//! the system's roots (a bad certificate is the answer "down", never ignored), at most five
//! redirects, every hop http(s) and, from a public host, never to a loopback, link-local or
//! private address written as an IP (`hop_refused`), no `Referer`, one deadline for the whole check, **no credentials of ours sent** (no token, no
//! key: only a user agent), and nothing read beyond the page's first byte. The system's proxy is
//! honoured, as Python's urllib does. The client is built by `github_http::build_client`.

use std::error::Error;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

use bureau_providers::uptime::{
    Failure, Outcome, Probe, State, classify, redact_url, state_for_status,
};
use reqwest::Url;
use reqwest::redirect::Policy;
use tokio::task::JoinSet;

use crate::github_http::{HttpClient, build_client};

const USER_AGENT: &str = "bureau-uptime";
/// uptime.py / net.py `_MAX_REDIRECTS`.
const MAX_REDIRECTS: usize = 5;

pub struct HttpProbe {
    client: HttpClient,
}

impl HttpProbe {
    /// Fails (with a text that carries no address) if the HTTP client can't be built.
    pub fn new() -> Result<Self, String> {
        let policy =
            Policy::custom(
                |attempt| match hop_refused(attempt.previous(), attempt.url()) {
                    Some(why) => attempt.error(why),
                    None => attempt.follow(),
                },
            );
        let client = build_client(policy)
            .map_err(|e| format!("couldn't set up the HTTPS client: {}", e.without_url()))?;
        Ok(Self { client })
    }
}

/// An address on this computer or its own network: not something a public site may send us to.
fn internal_v4(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
}

fn internal_v6(ip: Ipv6Addr) -> bool {
    // An IPv4 address in IPv6 clothes (`::ffff:127.0.0.1`) is judged as the IPv4 one.
    if let Some(v4) = ip.to_ipv4_mapped() {
        return internal_v4(v4);
    }
    ip.is_loopback() || ip.is_unspecified() || ip.is_unique_local() || ip.is_unicast_link_local()
}

/// Whether the host of `url` is an IP literal of this computer or its network (a host name is
/// not looked up here: nothing new is resolved to decide).
fn is_internal_literal(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => internal_v4(ip),
        Some(url::Host::Ipv6(ip)) => internal_v6(ip),
        _ => false,
    }
}

/// Why the redirect to `hop` is refused (None: follow it). `previous` is every address already
/// visited, the first being the one in config.toml. Refused: more than five redirects; a hop
/// that is not http(s) (`file:`, `ftp:`...); a hop to an internal IP literal when the address
/// the person configured was not itself one (a public site must not aim the check at the
/// computer or the home network; a site on the home network may redirect inside it).
fn hop_refused(previous: &[Url], hop: &Url) -> Option<&'static str> {
    if previous.len() > MAX_REDIRECTS {
        return Some("too many redirects");
    }
    if !matches!(hop.scheme(), "http" | "https") {
        return Some("redirected to an address that isn't http(s)");
    }
    let configured_is_internal = previous.first().is_some_and(is_internal_literal);
    if !configured_is_internal && is_internal_literal(hop) {
        return Some("redirected from a public site to this computer's network");
    }
    None
}

impl Probe for HttpProbe {
    /// Called from a worker thread that the feed runner made with `spawn_blocking`.
    fn probe_all(&self, urls: &[String], timeout: Duration) -> Vec<Outcome> {
        let error = Outcome {
            state: State::Error,
            ms: 0,
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return vec![error; urls.len()];
        };
        runtime.block_on(async {
            let mut tasks = JoinSet::new();
            for (i, url) in urls.iter().enumerate() {
                let (client, url) = (self.client.clone(), url.clone());
                tasks.spawn(async move { (i, check(&client, &url, timeout).await) });
            }
            let mut out = vec![error; urls.len()];
            while let Some(done) = tasks.join_next().await {
                if let Ok((i, outcome)) = done {
                    out[i] = outcome;
                }
            }
            out
        })
    }
}

/// One site: the state and how long it took.
async fn check(client: &HttpClient, url: &str, timeout: Duration) -> Outcome {
    let started = Instant::now();
    let state = match tokio::time::timeout(timeout, attempt(client, url)).await {
        Ok(state) => state,
        Err(_) => classify(Failure::Timeout),
    };
    Outcome {
        state,
        ms: started.elapsed().as_millis() as u64,
    }
}

async fn attempt(client: &HttpClient, url: &str) -> State {
    let parsed = Url::parse(url);
    if !parsed
        .as_ref()
        .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
    {
        tracing::debug!("{} is not an http(s) address", redact_url(url));
        return classify(Failure::Other);
    }
    let result = async {
        let mut reply = client
            .get(url)
            .header("User-Agent", USER_AGENT)
            .send()
            .await?;
        // Wait for the first byte of the page, as Python does (headers alone could come from a
        // proxy or a stub); the rest is never read.
        reply.chunk().await?;
        // A redirect that reached us is one reqwest would not follow (a `Location` that isn't
        // an address it can use, such as `file:///...`): the site sent us nowhere, which is
        // "down", as Python's refused redirect was, and not the "up" of a 3xx status.
        let unfollowed = matches!(reply.status().as_u16(), 301 | 302 | 303 | 307 | 308)
            && reply.headers().contains_key("location");
        Ok::<_, reqwest::Error>((reply.status().as_u16(), unfollowed))
    }
    .await;
    match result {
        Ok((_, true)) => {
            tracing::debug!("{} redirected to an unusable address", redact_url(url));
            classify(Failure::BadReply)
        }
        Ok((status, false)) => {
            let state = state_for_status(status);
            if state != State::Up {
                tracing::debug!("{} answered {status}", redact_url(url));
            }
            state
        }
        Err(e) => {
            let e = e.without_url();
            let failure = failure_of(&e);
            tracing::debug!(
                "{} unreachable ({:?}): {}",
                redact_url(url),
                failure,
                if e.is_timeout() { "timeout" } else { "failed" }
            );
            classify(failure)
        }
    }
}

/// What a reqwest error means for the check (uptime.py `classify`): found by walking the error's
/// causes for the I/O error kind, a TLS error, or the words of a name lookup failure.
fn failure_of(e: &reqwest::Error) -> Failure {
    if e.is_timeout() {
        return Failure::Timeout;
    }
    if e.is_redirect() {
        return Failure::BadReply; // Python: the refused redirect was an HTTPError, "down"
    }
    let mut cause: Option<&(dyn Error + 'static)> = Some(e);
    while let Some(err) = cause {
        if is_tls(err) {
            return Failure::Tls;
        }
        if let Some(io) = err.downcast_ref::<io::Error>() {
            if io.get_ref().is_some_and(|inner| is_tls(inner)) {
                return Failure::Tls;
            }
            if let Some(f) = failure_of_io(io.kind()) {
                return f;
            }
        }
        if let Some(f) = failure_of_text(&err.to_string()) {
            return f;
        }
        cause = err.source();
    }
    Failure::Other
}

/// A TLS failure by type (the text markers in `failure_of_text` catch what arrives boxed).
fn is_tls(err: &(dyn Error + 'static)) -> bool {
    err.is::<rustls::Error>()
}

fn failure_of_io(kind: io::ErrorKind) -> Option<Failure> {
    use io::ErrorKind::*;
    match kind {
        ConnectionRefused | ConnectionReset | ConnectionAborted | UnexpectedEof | BrokenPipe => {
            Some(Failure::Refused)
        }
        TimedOut => Some(Failure::Timeout),
        NetworkUnreachable | HostUnreachable | NetworkDown | AddrNotAvailable => {
            Some(Failure::LocalNetwork)
        }
        _ => None,
    }
}

/// The words of the errors that have no type to look at: a failed name lookup (hyper's "dns
/// error", the C library's, Windows'), a connection closed before an answer, invalid HTTP.
fn failure_of_text(text: &str) -> Option<Failure> {
    let text = text.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if has(&[
        "corrupt message",
        "invalid peer certificate",
        "received fatal alert",
        "tls handshake",
    ]) {
        Some(Failure::Tls)
    } else if has(&[
        "dns error",
        "failed to lookup",
        "name or service not known",
        "no such host",
        "temporary failure in name resolution",
        "nodename nor servname",
    ]) {
        Some(Failure::Dns)
    } else if has(&["incomplete message", "connection closed", "unexpected eof"]) {
        Some(Failure::Refused)
    } else if has(&[
        "invalid http",
        "invalid header",
        "invalid status",
        "invalid uri",
    ]) {
        Some(Failure::BadReply)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    type Heads = Arc<Mutex<Vec<String>>>;

    /// A server that answers each request with the next of `replies` (the last repeats) and
    /// records each request head.
    async fn serve(replies: Vec<Vec<u8>>) -> (u16, Heads) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let heads: Heads = Arc::default();
        let log = heads.clone();
        tokio::spawn(async move {
            let mut n = 0usize;
            while let Ok((mut s, _)) = listener.accept().await {
                let reply = replies[n.min(replies.len() - 1)].clone();
                n += 1;
                let log = log.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let got = s.read(&mut buf).await.unwrap_or(0);
                    log.lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&buf[..got]).into_owned());
                    let _ = s.write_all(&reply).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        (port, heads)
    }

    fn http(status: &str, extra: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn redirect(to: &str) -> Vec<u8> {
        http("302 Found", &format!("Location: {to}\r\n"), "")
    }

    async fn state_of(url: &str) -> State {
        let probe = HttpProbe::new().unwrap();
        check(&probe.client, url, Duration::from_secs(5))
            .await
            .state
    }

    #[tokio::test]
    async fn a_page_is_up_and_an_error_status_is_down() {
        let (port, heads) = serve(vec![http("200 OK", "", "hello")]).await;
        assert_eq!(
            state_of(&format!("http://127.0.0.1:{port}/")).await,
            State::Up
        );
        let head = heads.lock().unwrap()[0].to_ascii_lowercase();
        assert!(head.contains("user-agent: bureau-uptime"), "{head}");
        assert!(!head.contains("authorization"), "{head}");
        for status in [
            "404 Not Found",
            "500 Internal Server Error",
            "503 Service Unavailable",
        ] {
            let (port, _) = serve(vec![http(status, "", "")]).await;
            assert_eq!(
                state_of(&format!("http://127.0.0.1:{port}/")).await,
                State::Down,
                "{status}"
            );
        }
        // 204: no body at all, still up.
        let (port, _) = serve(vec![http("204 No Content", "", "")]).await;
        assert_eq!(
            state_of(&format!("http://127.0.0.1:{port}/")).await,
            State::Up
        );
    }

    #[tokio::test]
    async fn redirects_are_followed_up_to_five() {
        let (end, _) = serve(vec![http("200 OK", "", "ok")]).await;
        let (mid, _) = serve(vec![redirect(&format!("http://127.0.0.1:{end}/"))]).await;
        let (start, _) = serve(vec![redirect(&format!("http://127.0.0.1:{mid}/"))]).await;
        assert_eq!(
            state_of(&format!("http://127.0.0.1:{start}/")).await,
            State::Up
        );

        // A server that redirects to itself for ever: Python's refused redirect is "down".
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let count = Arc::new(Mutex::new(0usize));
        let counted = count.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                *counted.lock().unwrap() += 1;
                let reply = redirect(&format!("http://127.0.0.1:{port}/again"));
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let _ = s.write_all(&reply).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        assert_eq!(
            state_of(&format!("http://127.0.0.1:{port}/")).await,
            State::Down
        );
        assert_eq!(
            *count.lock().unwrap(),
            6,
            "the first request and five redirects"
        );
    }

    /// reqwest's default would send `Referer: <the page that redirected>` on the next hop, and
    /// the first address can carry a key in its path or query.
    #[tokio::test]
    async fn a_redirect_carries_no_referer() {
        let (end, end_heads) = serve(vec![http("200 OK", "", "ok")]).await;
        let (start, start_heads) =
            serve(vec![redirect(&format!("http://127.0.0.1:{end}/second"))]).await;
        assert_eq!(
            state_of(&format!("http://127.0.0.1:{start}/first?key=SECRET")).await,
            State::Up
        );
        let first = start_heads.lock().unwrap()[0].to_ascii_lowercase();
        let second = end_heads.lock().unwrap()[0].to_ascii_lowercase();
        assert!(first.starts_with("get /first?key=secret "), "{first}");
        assert!(
            second.starts_with("get /second "),
            "the redirect was followed: {second}"
        );
        assert!(
            !second.contains("referer") && !second.contains("secret"),
            "{second}"
        );
    }

    #[tokio::test]
    async fn a_redirect_to_another_scheme_is_refused_and_nothing_else_is_asked() {
        for to in ["file:///etc/passwd", "ftp://127.0.0.1:1/x", "gopher://x/"] {
            let (port, heads) = serve(vec![redirect(to)]).await;
            assert_eq!(
                state_of(&format!("http://127.0.0.1:{port}/")).await,
                State::Down,
                "{to}"
            );
            assert_eq!(heads.lock().unwrap().len(), 1, "{to}");
        }
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn every_hop_must_be_http_or_https() {
        let first = [url("https://example.com/")];
        assert_eq!(hop_refused(&first, &url("https://example.org/")), None);
        assert_eq!(hop_refused(&first, &url("http://example.org/")), None);
        for bad in [
            "file:///etc/passwd",
            "ftp://example.org/",
            "data:text/plain,hi",
            "javascript:alert(1)",
        ] {
            assert!(hop_refused(&first, &url(bad)).is_some(), "{bad}");
        }
    }

    #[test]
    fn a_public_site_may_not_send_the_check_to_this_computers_network() {
        let public = [url("https://example.com/")];
        let by_ip_public = [url("http://93.184.216.34/")];
        for bad in [
            "http://127.0.0.1/",
            "http://127.1.2.3:8080/x",
            "http://[::1]/",
            "http://169.254.169.254/latest/meta-data/",
            "http://[fe80::1]/",
            "http://10.0.0.5/",
            "http://172.16.0.1/",
            "http://192.168.1.27/",
            "http://[fd00::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:192.168.1.1]/",
            "http://0.0.0.0/",
            "http://2130706433/", // 127.0.0.1 as one number: the URL parser reads it as an IP
        ] {
            assert!(hop_refused(&public, &url(bad)).is_some(), "{bad}");
            assert!(hop_refused(&by_ip_public, &url(bad)).is_some(), "{bad}");
            // After other hops, the first address is still the one that counts.
            let chain = [public[0].clone(), url("https://cdn.example.net/")];
            assert!(hop_refused(&chain, &url(bad)).is_some(), "{bad}");
        }
        // Public targets, and host names (not looked up here), are fine.
        for ok in [
            "https://example.org/",
            "http://93.184.216.34/",
            "http://[2606:2800:220:1::1]/",
            "http://localhost.example.org/",
            "http://172.32.0.1/", // just outside 172.16.0.0/12
        ] {
            assert_eq!(hop_refused(&public, &url(ok)), None, "{ok}");
        }
    }

    #[test]
    fn a_site_on_this_network_may_redirect_inside_it() {
        for start in [
            "http://127.0.0.1:8080/",
            "http://192.168.1.27/",
            "http://[::1]/",
        ] {
            let first = [url(start)];
            assert_eq!(hop_refused(&first, &url("http://127.0.0.1:9/x")), None);
            assert_eq!(hop_refused(&first, &url("http://192.168.1.99/")), None);
        }
    }

    #[test]
    fn more_than_five_redirects_are_refused() {
        let hops: Vec<Url> = (0..=MAX_REDIRECTS)
            .map(|_| url("https://a.example/"))
            .collect();
        assert_eq!(
            hop_refused(&hops[..MAX_REDIRECTS], &url("https://a.example/")),
            None
        );
        assert_eq!(
            hop_refused(&hops, &url("https://a.example/")),
            Some("too many redirects")
        );
    }

    #[tokio::test]
    async fn a_refused_connection_is_down() {
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };
        assert_eq!(
            state_of(&format!("http://127.0.0.1:{port}/")).await,
            State::Down
        );
    }

    #[tokio::test]
    async fn no_answer_in_time_is_a_failed_check_not_an_outage() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (_s, _) = listener.accept().await.unwrap();
            std::future::pending::<()>().await;
        });
        let probe = HttpProbe::new().unwrap();
        let started = Instant::now();
        let got = check(
            &probe.client,
            &format!("http://127.0.0.1:{port}/"),
            Duration::from_millis(300),
        )
        .await;
        assert_eq!(got.state, State::Error);
        assert!(got.ms >= 250 && started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn a_server_that_is_not_tls_behind_https_is_down() {
        let (port, _) = serve(vec![http("200 OK", "", "plain")]).await;
        assert_eq!(
            state_of(&format!("https://127.0.0.1:{port}/")).await,
            State::Down
        );
    }

    #[tokio::test]
    async fn an_answer_that_is_not_http_is_down() {
        let (port, _) = serve(vec![b"this is not http\r\n\r\n".to_vec()]).await;
        assert_eq!(
            state_of(&format!("http://127.0.0.1:{port}/")).await,
            State::Down
        );
    }

    #[tokio::test]
    async fn an_address_that_is_not_http_is_a_failed_check_without_any_connection() {
        for url in [
            "ftp://example.com/",
            "not a url",
            "",
            "file:///etc/passwd",
            "https:///x",
        ] {
            assert_eq!(state_of(url).await, State::Error, "{url:?}");
        }
    }

    #[test]
    fn a_name_that_does_not_resolve_is_a_failed_check() {
        for text in [
            "dns error: failed to lookup address information: Name or service not known",
            "No such host is known. (os error 11001)",
            "Temporary failure in name resolution",
        ] {
            assert_eq!(failure_of_text(text), Some(Failure::Dns), "{text}");
            assert_eq!(classify(failure_of_text(text).unwrap()), State::Error);
        }
        assert_eq!(
            failure_of_text("connection closed before message completed"),
            Some(Failure::Refused)
        );
        assert_eq!(failure_of_text("something else"), None);
        for text in [
            "received corrupt message of type InvalidContentType",
            "invalid peer certificate: UnknownIssuer",
            "received fatal alert: HandshakeFailure",
        ] {
            assert_eq!(failure_of_text(text), Some(Failure::Tls), "{text}");
            assert_eq!(classify(Failure::Tls), State::Down);
        }
    }

    #[test]
    fn io_error_kinds_are_told_apart() {
        use io::ErrorKind::*;
        for (kind, state) in [
            (ConnectionRefused, State::Down),
            (ConnectionReset, State::Down),
            (ConnectionAborted, State::Down),
            (TimedOut, State::Error),
            (NetworkUnreachable, State::Error),
            (HostUnreachable, State::Error),
            (AddrNotAvailable, State::Error),
        ] {
            assert_eq!(classify(failure_of_io(kind).unwrap()), state, "{kind:?}");
        }
        assert_eq!(failure_of_io(PermissionDenied), None);
    }

    /// What the feed runner does: a blocking worker thread asks several sites at once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sites_are_checked_together_and_answered_in_order() {
        let (up, _) = serve(vec![http("200 OK", "", "x")]).await;
        let (down, _) = serve(vec![http("500 Oops", "", "")]).await;
        let urls = vec![
            format!("http://127.0.0.1:{down}/"),
            format!("http://127.0.0.1:{up}/"),
            "ftp://nope/".to_string(),
        ];
        let probe = Arc::new(HttpProbe::new().unwrap());
        let got =
            tokio::task::spawn_blocking(move || probe.probe_all(&urls, Duration::from_secs(5)))
                .await
                .unwrap();
        let states: Vec<State> = got.iter().map(|o| o.state).collect();
        assert_eq!(states, [State::Down, State::Up, State::Error]);
    }

    #[test]
    fn without_a_runtime_every_site_is_a_failed_check() {
        let probe = HttpProbe::new().unwrap();
        let got = probe.probe_all(&["http://127.0.0.1:1/".into()], Duration::from_secs(1));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].state, State::Error);
    }
}
