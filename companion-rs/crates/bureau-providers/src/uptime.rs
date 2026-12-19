//! Site uptime: is each website answering, and how fast. The Agenda tab's
//! "are these websites up?" list: the `uptime` message, not the computer's own uptime.
//!
//! Each site gets a `state` (PROTOCOL.md, `uptime`):
//!
//! - "up": it answered with a normal page (HTTP 200-399, after following redirects) within 10
//!   seconds.
//! - "down": the site itself said no: an HTTP error status (400-599), the connection refused or
//!   reset, or a TLS handshake / certificate failure. Visitors would get an error too.
//! - "error": the check couldn't tell: the name didn't resolve (DNS), no answer within 10
//!   seconds (timeout), this computer's network is unreachable, or something else went wrong on
//!   our side. Shown as "Check failed", not as an outage.
//!
//! `up` (true only for "up") is still sent for boards that don't know `state`.
//!
//! The deciding is pure and tested here. Asking the sites is the `Probe` (`bureau-runtime`'s
//! `uptime_http.rs`), which tells what went wrong as a `Failure`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bureau_core::board_slots;
use bureau_core::feed::{Feed, Payload, Policy};
use bureau_core::text::printable;
use serde_json::{Value, json};
use url::Url;

/// Rows on the board.
pub const MAX_SITES: usize = 6;
/// The most of an address that is logged.
const LOGGED_URL_MAX: usize = 160;
/// A check's whole limit (connect, redirects, first byte).
pub const TIMEOUT: Duration = Duration::from_secs(10);
pub const PERIOD: Duration = Duration::from_secs(60);
const FEED_TIMEOUT: Duration = Duration::from_secs(90);

pub use bureau_core::config::sites::Site;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Up,
    Down,
    Error,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Up => "up",
            State::Down => "down",
            State::Error => "error",
        }
    }
}

/// What went wrong when a site gave no usable answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The name didn't resolve.
    Dns,
    /// No answer in time: can't say whose fault.
    Timeout,
    /// The connection was refused, reset or aborted.
    Refused,
    /// The TLS handshake or the certificate check failed.
    Tls,
    /// Our side can't reach anything (network down or unreachable).
    LocalNetwork,
    /// It answered, but not with HTTP that makes sense, or redirected without end.
    BadReply,
    /// Anything else (a URL that isn't http(s), our own error).
    Other,
}

/// "down" or "error" for a failed check.
pub fn classify(failure: Failure) -> State {
    match failure {
        Failure::Refused | Failure::Tls | Failure::BadReply => State::Down,
        Failure::Dns | Failure::Timeout | Failure::LocalNetwork | Failure::Other => State::Error,
    }
}

/// The state for a site that answered with this HTTP status (after redirects).
pub fn state_for_status(status: u16) -> State {
    if (200..400).contains(&status) {
        State::Up
    } else {
        State::Down
    }
}

/// How one site's check ended and how long it took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub state: State,
    pub ms: u64,
}

/// Asks the sites. Blocking; checks them all at the same time, within `timeout` each, and
/// answers in the order given.
pub trait Probe: Send + Sync {
    fn probe_all(&self, urls: &[String], timeout: Duration) -> Vec<Outcome>;
}

/// One site's row in the `uptime` message.
pub fn row(site: &Site, outcome: Outcome) -> Value {
    json!({
        "name": board_slots::fit_printable(&site.name, board_slots::SITE_NAME),
        "up": outcome.state == State::Up,
        "state": outcome.state.as_str(),
        "ms": outcome.ms,
    })
}

pub struct Uptime {
    sites: Vec<Site>,
    probe: Arc<dyn Probe>,
    /// The last check and when it ended: a read this soon after it gets the same (the board
    /// forgot and asked for everything again; every other read is a round of its own).
    held: Mutex<Option<(Instant, Payload)>>,
    hold: Duration,
}

/// A reading is reused for this long. Under the feed's period, so a regular round always checks.
const HOLD: Duration = Duration::from_secs(50);

impl Uptime {
    pub fn new(mut sites: Vec<Site>, probe: Arc<dyn Probe>) -> Self {
        sites.truncate(MAX_SITES);
        Self {
            sites,
            probe,
            held: Mutex::new(None),
            hold: HOLD,
        }
    }

    /// Reuses a reading for `hold` instead of the usual time.
    #[cfg(test)]
    fn holding(mut self, hold: Duration) -> Self {
        self.hold = hold;
        self
    }

    /// Whether there is anything to check: else the board gets no `uptime`.
    pub fn available(&self) -> bool {
        !self.sites.is_empty()
    }

    /// Blocking (network). Checks every site at the same time.
    pub fn read(&self) -> Payload {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, payload)) = held.as_ref()
            && at.elapsed() < self.hold
        {
            return payload.clone();
        }
        let payload = self.check();
        *held = Some((Instant::now(), payload.clone()));
        payload
    }

    fn check(&self) -> Payload {
        let urls: Vec<String> = self.sites.iter().map(|s| s.url.clone()).collect();
        let outcomes = self.probe.probe_all(&urls, TIMEOUT);
        let rows: Vec<Value> = self
            .sites
            .iter()
            .enumerate()
            .map(|(i, site)| {
                // A probe that gave fewer answers than asked leaves "couldn't check", not "up".
                let outcome = outcomes.get(i).copied().unwrap_or(Outcome {
                    state: State::Error,
                    ms: 0,
                });
                row(site, outcome)
            })
            .collect();
        let mut payload = Payload::new();
        payload.insert("sites".into(), rows.into());
        payload
    }
}

// ---- config ------------------------------------------------------------------------------------

pub use bureau_core::text::hostname;

/// Scheme, host and port only, for logs: "https://example.com/…" (uptime sites can carry a key
/// in the path or query, or a login before the host). The login, the path, the query and the
/// fragment are dropped, with "/…" saying there was more; an address that can't be read is
/// "<url>". The text is printable and short, as it comes from a file.
pub fn redact_url(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return "<url>".into();
    };
    let Some(host) = parsed.host_str().filter(|h| !h.is_empty()) else {
        return "<url>".into();
    };
    let port = parsed.port().map_or_else(String::new, |p| format!(":{p}"));
    let more = !matches!(parsed.path(), "" | "/")
        || parsed.query().is_some()
        || parsed.fragment().is_some();
    printable(
        &format!(
            "{}://{host}{port}{}",
            parsed.scheme(),
            if more { "/…" } else { "" }
        ),
        LOGGED_URL_MAX,
    )
}

// ---- the feed ----------------------------------------------------------------------------------

/// Sends the checks every minute, changed or not. The source outlives a session.
pub struct UptimeFeed {
    source: Arc<Uptime>,
}

impl UptimeFeed {
    pub fn new(source: Arc<Uptime>) -> Self {
        Self { source }
    }
}

impl Feed for UptimeFeed {
    fn name(&self) -> &'static str {
        "uptime"
    }

    fn policy(&self) -> Policy {
        Policy {
            timeout: FEED_TIMEOUT,
            always: true,
            backoff: true,
            ..Policy::new(PERIOD)
        }
    }

    fn capabilities(&self) -> Vec<&'static str> {
        if self.source.available() {
            vec!["uptime"]
        } else {
            vec![]
        }
    }

    fn read(&mut self) -> Result<Option<Payload>, String> {
        Ok(Some(self.source.read()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scripted(Vec<Outcome>);

    impl Probe for Scripted {
        fn probe_all(&self, urls: &[String], timeout: Duration) -> Vec<Outcome> {
            assert_eq!(timeout, Duration::from_secs(10));
            assert!(urls.len() <= MAX_SITES);
            self.0.clone()
        }
    }

    fn site(name: &str, url: &str) -> Site {
        Site {
            name: name.into(),
            url: url.into(),
        }
    }

    #[test]
    fn what_went_wrong_decides_down_or_error() {
        use Failure::*;
        for (failure, state) in [
            (Refused, State::Down),
            (Tls, State::Down),
            (BadReply, State::Down),
            (Dns, State::Error),
            (Timeout, State::Error),
            (LocalNetwork, State::Error),
            (Other, State::Error),
        ] {
            assert_eq!(classify(failure), state, "{failure:?}");
        }
    }

    #[test]
    fn a_status_is_up_only_from_200_to_399() {
        for (status, state) in [
            (199, State::Down),
            (200, State::Up),
            (204, State::Up),
            (301, State::Up),
            (399, State::Up),
            (400, State::Down),
            (404, State::Down),
            (503, State::Down),
        ] {
            assert_eq!(state_for_status(status), state, "{status}");
        }
    }

    #[test]
    fn the_message_has_name_up_state_and_ms_in_the_protocol_shape() {
        let probe = Scripted(vec![
            Outcome {
                state: State::Up,
                ms: 182,
            },
            Outcome {
                state: State::Down,
                ms: 10004,
            },
            Outcome {
                state: State::Error,
                ms: 10002,
            },
        ]);
        let up = Uptime::new(
            vec![
                site("Client A", "https://a.example"),
                site("Portfolio", "https://b.example"),
                site("Staging", "https://c.example"),
            ],
            Arc::new(probe),
        );
        let message = Value::Object(up.read());
        assert_eq!(
            message,
            json!({"sites": [
                {"name": "Client A", "up": true, "state": "up", "ms": 182},
                {"name": "Portfolio", "up": false, "state": "down", "ms": 10004},
                {"name": "Staging", "up": false, "state": "error", "ms": 10002},
            ]})
        );
    }

    #[test]
    fn a_site_name_is_clipped_to_what_the_board_keeps_and_has_no_control_characters() {
        let probe = Scripted(vec![Outcome {
            state: State::Up,
            ms: 1,
        }]);
        let long = format!("{}\u{1b}[31m\n", "n".repeat(50));
        let up = Uptime::new(vec![site(&long, "https://a.example")], Arc::new(probe));
        let rows = Value::Object(up.read());
        assert_eq!(rows["sites"][0]["name"], json!("n".repeat(31)));
        let accents = Uptime::new(
            vec![site(&"é".repeat(20), "https://a.example")],
            Arc::new(Scripted(vec![])),
        );
        let rows = Value::Object(accents.read());
        assert_eq!(
            rows["sites"][0]["name"],
            json!("é".repeat(15)),
            "cut between characters"
        );
    }

    /// The board forgot and the feed reads again at once: the sites are not asked again for it.
    #[test]
    fn a_second_read_soon_after_the_first_is_not_another_round_of_checks() {
        use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
        struct Counting(AtomicU32);
        impl Probe for Arc<Counting> {
            fn probe_all(&self, urls: &[String], _timeout: Duration) -> Vec<Outcome> {
                self.0.fetch_add(1, SeqCst);
                urls.iter()
                    .map(|_| Outcome {
                        state: State::Up,
                        ms: 5,
                    })
                    .collect()
            }
        }
        let rounds = Arc::new(Counting(AtomicU32::new(0)));
        let up = Uptime::new(
            vec![site("a", "https://a.example")],
            Arc::new(rounds.clone()),
        );
        let first = up.read();
        assert_eq!(up.read(), first);
        assert_eq!(rounds.0.load(SeqCst), 1, "one round of checks");
        let later = Uptime::new(
            vec![site("a", "https://a.example")],
            Arc::new(rounds.clone()),
        )
        .holding(Duration::ZERO);
        later.read();
        later.read();
        assert_eq!(rounds.0.load(SeqCst), 3, "past its time a read checks");
    }

    #[test]
    fn at_most_six_sites_and_a_short_answer_is_never_up() {
        let many: Vec<Site> = (0..9)
            .map(|i| site(&format!("s{i}"), "https://x.example"))
            .collect();
        let up = Uptime::new(
            many,
            Arc::new(Scripted(vec![Outcome {
                state: State::Up,
                ms: 5,
            }])),
        );
        let sites = &Value::Object(up.read())["sites"];
        assert_eq!(sites.as_array().unwrap().len(), 6);
        assert_eq!(sites[0]["state"], json!("up"));
        assert_eq!(
            sites[1]["state"],
            json!("error"),
            "no answer is 'couldn't check'"
        );
        assert_eq!(sites[1]["up"], json!(false));
    }

    #[test]
    fn no_sites_means_no_capability() {
        let none = UptimeFeed::new(Arc::new(Uptime::new(
            Vec::new(),
            Arc::new(Scripted(vec![])),
        )));
        assert!(none.capabilities().is_empty());
        let one = UptimeFeed::new(Arc::new(Uptime::new(
            vec![site("a", "https://a.example")],
            Arc::new(Scripted(vec![])),
        )));
        assert_eq!(one.capabilities(), vec!["uptime"]);
        let p = one.policy();
        assert_eq!(p.period, Duration::from_secs(60));
        assert!(p.always && p.backoff && !p.steady);
    }

    #[test]
    fn hosts_and_logged_addresses() {
        assert_eq!(
            hostname("https://Example.com/x?y=1").as_deref(),
            Some("example.com")
        );
        assert_eq!(
            hostname("https://user:pw@example.com:8443/").as_deref(),
            Some("example.com")
        );
        assert_eq!(hostname("http://[::1]:80/").as_deref(), Some("::1"));
        assert_eq!(hostname("example.com/x"), None);
        assert_eq!(hostname("mailto:me@example.com"), None, "no host");
        assert_eq!(hostname("https://"), None);
        // The way the check reads it (and a browser does), unlike Python's urlsplit: slashes
        // before the host are ignored, so this is the address https://x/.
        assert_eq!(hostname("https:///x").as_deref(), Some("x"));
        assert_eq!(
            hostname("https://[2001:DB8::1]/").as_deref(),
            Some("2001:db8::1")
        );
        assert_eq!(
            hostname("http://192.168.1.5:8080/").as_deref(),
            Some("192.168.1.5")
        );
        assert_eq!(redact_url("https://example.com/"), "https://example.com");
        assert_eq!(redact_url("https://example.com"), "https://example.com");
        assert_eq!(
            redact_url("https://u:pw@example.com:8443/a?key=SECRET"),
            "https://example.com:8443/…"
        );
        assert_eq!(
            redact_url("https://example.com/?key=SECRET"),
            "https://example.com/…"
        );
        assert_eq!(redact_url("not a url"), "<url>");
        assert_eq!(redact_url(""), "<url>");
        assert_eq!(redact_url("mailto:me@example.com"), "<url>");
        // Login, path, query and fragment all go; only the way to the host stays.
        for (given, shown) in [
            (
                "https://u:pw@example.com/#frag-SECRET",
                "https://example.com/…",
            ),
            ("https://example.com/#frag-SECRET", "https://example.com/…"),
            (
                "http://Example.COM:8080/a/b?k=SECRET#f",
                "http://example.com:8080/…",
            ),
            ("https://[::1]:9443/x?k=SECRET", "https://[::1]:9443/…"),
            (
                "http://192.168.1.5/health?token=SECRET",
                "http://192.168.1.5/…",
            ),
            ("https://token@example.com", "https://example.com"),
        ] {
            assert_eq!(redact_url(given), shown, "{given}");
        }
        // Text from a file may hold anything: no control characters get into a log line, and
        // the line is short.
        let nasty = redact_url("https://exa\u{1b}mple.com/\nforged log line");
        assert!(!nasty.chars().any(char::is_control), "{nasty:?}");
        let long = redact_url(&format!("https://{}.example/", "a".repeat(400)));
        assert!(long.len() <= LOGGED_URL_MAX, "{}", long.len());
        assert!(!redact_url("https://example.com/a?key=SECRET").contains("SECRET"));
    }
}
