//! The door to the websites of the Agenda tab's uptime list: a
//! `bureau_providers::uptime::Probe` over reqwest.
//!
//! These are the user's own sites, on any host, so unlike the services' door (`web_http.rs`) it
//! is not limited to a list of hosts; what is held instead: http(s) only, TLS verified against
//! the system's roots (a bad certificate is the answer "down", never ignored), at most five
//! redirects, every hop http(s), no `Referer`, one deadline for the whole check, **no credentials
//! of ours sent** (no token, no key: only a user agent), and nothing read beyond the page's first
//! byte.
//!
//! Redirects are followed by hand, by the rule both doors share (`redirects.rs`), and each hop is judged by the addresses its host resolves to,
//! not by how the address is written (`localhost`, `x.local`, a name with a record for 127.0.0.1
//! are as internal as `127.0.0.1`): from a site that is public, a hop whose host resolves to any
//! internal address (`internal_ip`) is refused; a site that itself resolves only to internal
//! addresses (`router.lan`) may redirect inside the network. The connection goes only to the
//! addresses that were checked (`build_pinned_client`), so a second lookup can't answer
//! differently. The system's proxy is therefore not used: it would look the name up itself.

use std::error::Error;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bureau_providers::uptime::{
    Failure, Outcome, Probe, State, classify, redact_url, state_for_status,
};
use tokio::task::JoinSet;
use url::{Host, Url};

use crate::http_exchange::build_pinned_client;
use crate::redirects::{MAX_REDIRECTS, Refused, Trail, moved};

const USER_AGENT: &str = "bureau-uptime";

/// What a name lookup answers: the addresses, in the order given.
pub(crate) type Lookup<'a> = Pin<Box<dyn Future<Output = io::Result<Vec<IpAddr>>> + Send + 'a>>;

/// Where names are looked up; a test puts a fake one here.
pub(crate) trait Resolve: Send + Sync {
    fn lookup<'a>(&'a self, host: &'a str, port: u16) -> Lookup<'a>;
}

/// The operating system's resolver.
pub(crate) struct SystemResolver;

impl Resolve for SystemResolver {
    fn lookup<'a>(&'a self, host: &'a str, port: u16) -> Lookup<'a> {
        Box::pin(async move {
            let found = tokio::net::lookup_host((host, port)).await?;
            Ok(found.map(|a| a.ip()).collect())
        })
    }
}

/// What a check needs besides the address: the resolver and the verdict on an address.
#[derive(Clone)]
pub(crate) struct Door {
    pub resolver: Arc<dyn Resolve>,
    pub internal: fn(IpAddr) -> bool,
}

pub struct HttpProbe {
    door: Door,
}

impl HttpProbe {
    /// Fails (with a text that carries no address) if the HTTP client can't be built.
    pub fn new() -> Result<Self, String> {
        // Every hop builds its own client; build one now so a failure shows at start-up.
        build_pinned_client(None, &[])
            .map_err(|e| format!("couldn't set up the HTTPS client: {}", e.without_url()))?;
        Ok(Self {
            door: Door {
                resolver: Arc::new(SystemResolver),
                internal: internal_ip,
            },
        })
    }
}

/// An IPv4 address on this computer or its own network, or one that is not a public unicast
/// address at all: not something a public site may send us to.
fn internal_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || a == 0 // 0.0.0.0/8 ("this network")
        || (a == 100 && (64..128).contains(&b)) // 100.64.0.0/10 (carrier-grade NAT, Tailscale)
        || a >= 240 // 240.0.0.0/4 (reserved)
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24 (protocol assignments)
        || (a == 192 && b == 0 && c == 2) // documentation
        || (a == 198 && (b == 18 || b == 19)) // 198.18.0.0/15 (benchmarking)
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
}

/// An IPv6 address judged as internal unless it is global unicast (2000::/3); an IPv4 address
/// in IPv6 clothes is judged as the IPv4 one.
fn internal_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let v4_of =
        |hi: u16, lo: u16| Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
    // ::/96 (compatible, also :: and ::1), ::ffff:0:0/96 (mapped), 64:ff9b::/96 (NAT64).
    let embedded = if s[..6] == [0; 6]
        || s[..6] == [0, 0, 0, 0, 0, 0xffff]
        || s[..6] == [0x64, 0xff9b, 0, 0, 0, 0]
    {
        Some(v4_of(s[6], s[7]))
    } else if s[0] == 0x2002 {
        // 2002::/16 (6to4): the IPv4 address is the next 32 bits.
        Some(v4_of(s[1], s[2]))
    } else {
        None
    };
    if let Some(v4) = embedded {
        return internal_v4(v4);
    }
    let global = (s[0] & 0xe000) == 0x2000;
    !global
        || ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local()
        || (s[0] & 0xffc0) == 0xfec0 // fec0::/10 (site-local, deprecated)
        || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
        || (s[0] == 0x2001 && s[1] == 0) // Teredo: hides an IPv4 address
}

pub(crate) fn internal_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => internal_v4(v4),
        IpAddr::V6(v6) => internal_v6(v6),
    }
}

fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
}

/// The addresses `url`'s host stands for: an IP literal is itself, a name is looked up (once).
pub(crate) async fn addresses(door: &Door, url: &Url) -> io::Result<Vec<IpAddr>> {
    let port = url.port_or_known_default().unwrap_or(80);
    match url.host() {
        Some(Host::Ipv4(ip)) => Ok(vec![IpAddr::V4(ip)]),
        Some(Host::Ipv6(ip)) => Ok(vec![IpAddr::V6(ip)]),
        Some(Host::Domain(name)) => door.resolver.lookup(name, port).await,
        None => Err(io::ErrorKind::InvalidInput.into()),
    }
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
                let (door, url) = (self.door.clone(), url.clone());
                tasks.spawn(async move { (i, check(&door, &url, timeout).await) });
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
async fn check(door: &Door, url: &str, timeout: Duration) -> Outcome {
    let started = Instant::now();
    let state = match tokio::time::timeout(timeout, attempt(door, url)).await {
        Ok(state) => state,
        Err(_) => classify(Failure::Timeout),
    };
    Outcome {
        state,
        ms: started.elapsed().as_millis() as u64,
    }
}

/// What one hop answered.
enum Hop {
    Answer(u16),
    /// A redirect: where to (None: a `Location` that is no address we can use).
    Moved(Option<Url>),
}

/// One request, to `url` at `addrs` only, no redirect followed.
async fn fetch_hop(url: &Url, addrs: &[IpAddr]) -> Result<Hop, reqwest::Error> {
    let port = url.port_or_known_default().unwrap_or(80);
    let socket: Vec<SocketAddr> = addrs.iter().map(|ip| SocketAddr::new(*ip, port)).collect();
    let domain = match url.host() {
        Some(Host::Domain(name)) => Some(name),
        _ => None,
    };
    let client = build_pinned_client(domain, &socket)?;
    let mut reply = client
        .get(url.as_str())
        .header("User-Agent", USER_AGENT)
        .send()
        .await?;
    let status = reply.status().as_u16();
    if moved(status) && reply.headers().contains_key("location") {
        let next = reply
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| url.join(v).ok());
        return Ok(Hop::Moved(next));
    }
    // Wait for the first byte of the page, as Python does (headers alone could come from a
    // proxy or a stub); the rest is never read.
    reply.chunk().await?;
    Ok(Hop::Answer(status))
}

async fn attempt(door: &Door, url: &str) -> State {
    let Some(mut current) = Url::parse(url).ok().filter(is_web) else {
        tracing::debug!("{} is not an http(s) address", redact_url(url));
        return classify(Failure::Other);
    };
    let mut trail = Trail::new(door.internal);
    for _ in 0..=MAX_REDIRECTS {
        let host = current.host_str().unwrap_or_default().to_owned();
        let addrs = match trail.kept(&host) {
            Some(kept) => Ok(kept),
            None => match addresses(door, &current).await {
                Ok(found) => trail.admit(&host, found),
                Err(_) => Err(Refused::Unresolved),
            },
        };
        let addrs = match addrs {
            Ok(a) if !a.is_empty() => a,
            Ok(_) | Err(Refused::Unresolved) => {
                tracing::debug!("{} didn't resolve", redact_url(url));
                return classify(Failure::Dns);
            }
            Err(Refused::Inside) => {
                tracing::debug!(
                    "{} redirected from a public site to this computer's network",
                    redact_url(url)
                );
                return classify(Failure::BadReply);
            }
        };
        match fetch_hop(&current, &addrs).await {
            Ok(Hop::Answer(status)) => {
                let state = state_for_status(status);
                if state != State::Up {
                    tracing::debug!("{} answered {status}", redact_url(url));
                }
                return state;
            }
            Ok(Hop::Moved(Some(next))) if is_web(&next) => current = next,
            Ok(Hop::Moved(_)) => {
                // `file:`, `ftp:`...: the site sent us nowhere, which is "down", as Python's
                // refused redirect was, and not the "up" of a 3xx status.
                tracing::debug!("{} redirected to an unusable address", redact_url(url));
                return classify(Failure::BadReply);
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
                return classify(failure);
            }
        }
    }
    tracing::debug!("{} redirected too many times", redact_url(url));
    classify(Failure::BadReply)
}

/// What a reqwest error means for the check: found by walking the error's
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
    use std::collections::HashMap;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    type Heads = Arc<Mutex<Vec<String>>>;

    /// A server that answers each request with the next of `replies` (the last repeats) and
    /// records each request head.
    async fn serve(replies: Vec<Vec<u8>>) -> (u16, Heads) {
        serve_on("127.0.0.1:0", replies).await
    }

    async fn serve_on(at: &str, replies: Vec<Vec<u8>>) -> (u16, Heads) {
        let listener = TcpListener::bind(at).await.unwrap();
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
        state_with(&Arc::new(Fake::default()), internal_ip, url).await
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

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn every_address_that_is_not_public_is_internal() {
        for bad in [
            "127.0.0.1",
            "127.1.2.3",
            "::1",
            "169.254.169.254",
            "fe80::1",
            "10.0.0.5",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.27",
            "fd00::1",
            "fc00::1",
            "0.0.0.0",
            "0.1.2.3",
            "::",
            "100.64.0.1",
            "100.127.255.254",
            "255.255.255.255",
            "224.0.0.1",
            "240.0.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "ff02::1",
            "fec0::1",
            "febf::1",
            // An IPv4 address inside an IPv6 one, in each of the four ways of writing it.
            "::7f00:1",
            "::127.0.0.1",
            "::192.168.1.1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.1",
            "::ffff:100.64.0.1",
            "64:ff9b::7f00:1",
            "64:ff9b::a00:5",
            "64:ff9b::c0a8:101",
            "2002:7f00:1::",
            "2002:a00:5::1",
            "2002:c0a8:101::",
            "2001:db8::1",
            "2001::1",
        ] {
            assert!(internal_ip(ip(bad)), "{bad}");
        }
        for ok in [
            "93.184.216.34",
            "8.8.8.8",
            "172.32.0.1",
            "172.15.255.255",
            "100.63.255.255",
            "100.128.0.1",
            "1.1.1.1",
            "2606:2800:220:1::1",
            "2a00:1450:4001::1",
            "::ffff:93.184.216.34",
            "64:ff9b::5db8:d822",
            "2002:5db8:d822::1",
        ] {
            assert!(!internal_ip(ip(ok)), "{ok}");
        }
    }

    /// The names a test uses, and what each answers (one answer per lookup, the last repeating).
    #[derive(Default)]
    struct Fake {
        answers: Mutex<HashMap<String, Vec<Vec<IpAddr>>>>,
        calls: Mutex<Vec<String>>,
    }

    impl Fake {
        fn name(self, host: &str, answers: &[&[&str]]) -> Self {
            let list = answers
                .iter()
                .map(|a| a.iter().map(|t| ip(t)).collect())
                .collect();
            self.answers.lock().unwrap().insert(host.into(), list);
            self
        }

        fn lookups_of(&self, host: &str) -> usize {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|h| *h == host)
                .count()
        }
    }

    impl Resolve for Fake {
        fn lookup<'a>(&'a self, host: &'a str, _port: u16) -> Lookup<'a> {
            Box::pin(async move {
                let n = self.lookups_of(host);
                self.calls.lock().unwrap().push(host.into());
                let answers = self.answers.lock().unwrap();
                let list = answers.get(host).ok_or(io::ErrorKind::NotFound)?;
                Ok(list[n.min(list.len() - 1)].clone())
            })
        }
    }

    /// For the tests that need a "public" server on this computer: 127.0.0.2 counts as public.
    fn loopback_two_is_public(addr: IpAddr) -> bool {
        addr != ip("127.0.0.2") && internal_ip(addr)
    }

    fn door(fake: &Arc<Fake>, internal: fn(IpAddr) -> bool) -> Door {
        Door {
            resolver: fake.clone(),
            internal,
        }
    }

    async fn state_with(fake: &Arc<Fake>, internal: fn(IpAddr) -> bool, url: &str) -> State {
        check(&door(fake, internal), url, Duration::from_secs(5))
            .await
            .state
    }

    #[tokio::test]
    async fn a_public_site_may_not_send_the_check_to_a_name_that_is_internal() {
        // The names resolve to this computer, the home network, a 6to4-wrapped loopback.
        let fake = Arc::new(
            Fake::default()
                .name("pub.test", &[&["127.0.0.2"]])
                .name("localhost", &[&["127.0.0.1", "::1"]])
                .name("nas.local", &[&["127.0.0.1"]])
                .name("printer", &[&["127.0.0.1"]])
                .name("evil.test", &[&["127.0.0.1"]])
                .name("mixed.test", &[&["93.184.216.34", "127.0.0.1"]])
                .name("lan.test", &[&["10.0.0.5"]])
                .name("home.test", &[&["192.168.1.1"]])
                .name("six.test", &[&["2002:7f00:1::"]]),
        );
        for host in [
            "localhost",
            "nas.local",
            "printer",
            "evil.test",
            "mixed.test",
            "lan.test",
            "home.test",
            "six.test",
        ] {
            let (inner, inner_heads) = serve(vec![http("200 OK", "", "secret")]).await;
            let (outer, _) = serve_on(
                "127.0.0.2:0",
                vec![redirect(&format!("http://{host}:{inner}/admin"))],
            )
            .await;
            let got = state_with(
                &fake,
                loopback_two_is_public,
                &format!("http://pub.test:{outer}/"),
            )
            .await;
            assert_eq!(got, State::Down, "{host}");
            assert!(inner_heads.lock().unwrap().is_empty(), "{host} was asked");
            assert_eq!(fake.lookups_of(host), 1, "{host}");
        }
        // The same by literal.
        for literal in [
            "127.0.0.1",
            "[::1]",
            "10.0.0.5",
            "[::ffff:127.0.0.1]",
            "100.64.0.1",
        ] {
            let (outer, _) = serve_on(
                "127.0.0.2:0",
                vec![redirect(&format!("http://{literal}:9/"))],
            )
            .await;
            let got = state_with(
                &fake,
                loopback_two_is_public,
                &format!("http://pub.test:{outer}/"),
            )
            .await;
            assert_eq!(got, State::Down, "{literal}");
        }
    }

    #[tokio::test]
    async fn a_site_on_the_home_network_may_redirect_inside_it() {
        let fake = Arc::new(
            Fake::default()
                .name("router.lan", &[&["127.0.0.1"]])
                .name("other.lan", &[&["127.0.0.1"]]),
        );
        let (end, end_heads) = serve(vec![http("200 OK", "", "ok")]).await;
        for to in [
            format!("http://other.lan:{end}/x"),
            format!("http://127.0.0.1:{end}/x"),
        ] {
            let (start, _) = serve(vec![redirect(&to)]).await;
            let got = state_with(&fake, internal_ip, &format!("http://router.lan:{start}/")).await;
            assert_eq!(got, State::Up, "{to}");
        }
        assert_eq!(end_heads.lock().unwrap().len(), 2);
    }

    /// A name that answers with a public address and then, the second time it is asked, with
    /// 127.0.0.1: the check asks once per hop and connects only to what that answer said.
    #[tokio::test]
    async fn a_second_lookup_cannot_change_where_the_check_connects() {
        let fake = Arc::new(
            Fake::default()
                .name("pub.test", &[&["127.0.0.2"]])
                .name("rebind.test", &[&["127.0.0.2"], &["127.0.0.1"]]),
        );
        // The address the name will answer with the second time must be on the same port. The
        // OS picked that port for 127.0.0.2 alone, so another test may hold it on 127.0.0.1:
        // pick again then.
        let mut attempt = 0;
        let (checked, checked_heads, other) = loop {
            let (checked, heads) = serve_on("127.0.0.2:0", vec![http("200 OK", "", "ok")]).await;
            match TcpListener::bind(("127.0.0.1", checked)).await {
                Ok(other) => break (checked, heads, other),
                Err(_) if attempt < 50 => attempt += 1,
                Err(e) => panic!("no port free on both loopback addresses: {e}"),
            }
        };
        let hit = Arc::new(Mutex::new(0usize));
        let counted = hit.clone();
        tokio::spawn(async move {
            while let Ok((_s, _)) = other.accept().await {
                *counted.lock().unwrap() += 1;
            }
        });
        let (outer, _) = serve_on(
            "127.0.0.2:0",
            vec![redirect(&format!("http://rebind.test:{checked}/"))],
        )
        .await;
        let got = state_with(
            &fake,
            loopback_two_is_public,
            &format!("http://pub.test:{outer}/"),
        )
        .await;
        assert_eq!(got, State::Up);
        assert_eq!(checked_heads.lock().unwrap().len(), 1);
        assert_eq!(*hit.lock().unwrap(), 0, "the second answer was never used");
        assert_eq!(fake.lookups_of("rebind.test"), 1);

        // The first hop too: it connects to the first answer, not to a later one.
        let fake = Arc::new(Fake::default().name("rebind.test", &[&["127.0.0.2"], &["10.0.0.5"]]));
        let (port, heads) = serve_on("127.0.0.2:0", vec![http("200 OK", "", "ok")]).await;
        assert_eq!(
            state_with(
                &fake,
                loopback_two_is_public,
                &format!("http://rebind.test:{port}/")
            )
            .await,
            State::Up
        );
        assert_eq!(heads.lock().unwrap().len(), 1);
        assert_eq!(fake.lookups_of("rebind.test"), 1);
    }

    #[tokio::test]
    async fn a_name_that_does_not_resolve_is_a_failed_check_not_a_connection() {
        let fake = Arc::new(Fake::default());
        assert_eq!(
            state_with(&fake, internal_ip, "http://nowhere.test/").await,
            State::Error
        );
    }

    /// `n` redirects and then a page: the chain's first address.
    async fn chain(n: usize) -> String {
        let (mut port, _) = serve(vec![http("200 OK", "", "ok")]).await;
        for _ in 0..n {
            let (next, _) = serve(vec![redirect(&format!("http://127.0.0.1:{port}/"))]).await;
            port = next;
        }
        format!("http://127.0.0.1:{port}/")
    }

    #[tokio::test]
    async fn five_redirects_are_followed_and_a_sixth_is_down() {
        assert_eq!(state_of(&chain(5).await).await, State::Up);
        assert_eq!(state_of(&chain(6).await).await, State::Down);
        assert_eq!(state_of(&chain(8).await).await, State::Down);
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
            &probe.door,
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
