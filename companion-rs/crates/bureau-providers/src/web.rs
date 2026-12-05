//! What the integrations that talk to a web service share: one blocking request, the clock, and
//! when to try again after a failure (net.py `http_get` and `Backoff`).
//!
//! The service sources (Transit, STM) take a `WebGet` and a `Clock` instead of making requests and
//! reading the time themselves, so their tests run against recorded replies and a clock that
//! moves when the test says. The real `WebGet` is in `bureau-cli` (`web_http.rs`): the only
//! place a network client is built for these services.

use std::time::{Duration, Instant};

use jiff::tz::TimeZone;

use crate::localtime;

/// Why a request gave nothing. The text never carries the request's address or any header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebError {
    /// The service answered, with this HTTP status (anything but 2xx; a redirect is one: the
    /// services are asked with the key in a header, which no redirect is allowed to carry).
    Status(u16),
    /// No answer worth having: unreachable, too slow, too big, cut short, refused here.
    Failed(String),
}

impl std::fmt::Display for WebError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WebError::Status(code) => write!(f, "HTTP {code}"),
            WebError::Failed(why) => f.write_str(why),
        }
    }
}

impl WebError {
    /// The service refused the key (or the account): asking again will not change that.
    pub fn is_rejection(&self) -> bool {
        matches!(self, WebError::Status(401 | 403))
    }
}

/// The web services this program asks. A web door is made for one of them and answers for its
/// host alone, so a key made for one is never sent to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    /// The Transit app's API (`transit::API`), asked with an `apiKey` header.
    Transit,
    /// STM's open data (`stm::STATUS_URL`, `stm::TRIPS_URL`), asked with an `apiKey` header.
    Stm,
    /// The GitHub API (`github::API`), asked with an `Authorization` header (the token).
    Github,
    /// LRCLIB's synced lyrics (`lyrics::API`), asked with no credential at all.
    Lrclib,
    /// Govee's developer API (`govee_cloud::API`), asked with a `Govee-API-Key` header.
    Govee,
}

/// One GET: the reply's body, at most `max_bytes` of it, within `timeout` for the whole exchange.
/// Blocking; the feeds call it on a worker thread.
pub trait WebGet: Send + Sync {
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, WebError>;

    /// The general form: a body may be sent, and every HTTP status comes back as a reply (an
    /// `Err` is only for an exchange that gave no answer). The default is `get` for a GET, with
    /// no headers back, and refuses a POST; the real door and test fakes override it.
    fn call(&self, request: &WebRequest<'_>) -> Result<WebReply, WebError> {
        if request.method != Method::Get || request.body.is_some() {
            return Err(WebError::Failed("this web door only does GET".into()));
        }
        match self.get(
            request.url,
            request.headers,
            request.max_bytes,
            request.timeout,
        ) {
            Ok(body) => Ok(WebReply {
                status: 200,
                headers: Vec::new(),
                body,
            }),
            Err(WebError::Status(status)) => Ok(WebReply {
                status,
                ..WebReply::default()
            }),
            Err(e) => Err(e),
        }
    }
}

/// How a request is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// A request that needs more than `WebGet::get`: a body to send, or the reply's status and headers
/// back (GitHub: GraphQL is a POST, `ETag` and the rate-limit headers are in the reply).
#[derive(Debug, Clone, Copy)]
pub struct WebRequest<'a> {
    pub method: Method,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: Option<&'a [u8]>,
    pub max_bytes: usize,
    pub timeout: Duration,
}

/// The answer to a `WebRequest`: the status whatever it is (the caller decides what a 304, a 401
/// or a 429 means), the reply's headers (names in lower case), and the body, which is read only
/// for a 2xx status (any other status has an empty body).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WebReply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl WebReply {
    /// The first header called `name` (give it in lower case).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Time as the integrations need it.
pub trait Clock: Send + Sync {
    /// Seconds since 1970-01-01 UTC.
    fn now(&self) -> f64;
    /// Seconds from some fixed moment, never going back (for waiting).
    fn mono(&self) -> f64;
    /// The time zone local time is read in (daylight saving included).
    fn zone(&self) -> TimeZone;
}

pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64())
    }

    fn mono(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    fn zone(&self) -> TimeZone {
        localtime::system_zone()
    }
}

/// When to try again: `period` after a success; after failures, `retry` doubling up to `cap`.
/// Starts ready, so the first attempt happens straight away. Times are `Clock::mono` seconds.
#[derive(Debug, Clone)]
pub struct Backoff {
    period: f64,
    retry: f64,
    cap: f64,
    failures: u32,
    next: Option<f64>,
}

impl Backoff {
    pub fn new(period: f64, retry: f64, cap: f64) -> Self {
        Self {
            period,
            retry,
            cap,
            failures: 0,
            next: None,
        }
    }

    pub fn ready(&self, now: f64) -> bool {
        self.next.is_none_or(|next| now >= next)
    }

    pub fn success(&mut self, now: f64) {
        self.failures = 0;
        self.next = Some(now + self.period);
    }

    /// Records a failure; returns the wait before the next try, in seconds.
    pub fn failure(&mut self, now: f64) -> f64 {
        self.failures = self.failures.saturating_add(1);
        let doubling = 2f64.powi(i32::try_from(self.failures - 1).unwrap_or(i32::MAX).min(60));
        let delay = (self.retry * doubling).min(self.cap);
        self.next = Some(now + delay);
        delay
    }
}

#[cfg(test)]
pub mod fakes {
    //! A clock the test moves and a web the test fills, shared by the sources' tests.

    use super::*;
    use std::sync::Mutex;

    pub struct FakeClock {
        pub ts: Mutex<f64>,
        pub mono: Mutex<f64>,
        pub zone: Mutex<TimeZone>,
    }

    impl FakeClock {
        pub fn at(ts: f64) -> std::sync::Arc<Self> {
            std::sync::Arc::new(Self {
                ts: Mutex::new(ts),
                mono: Mutex::new(0.0),
                zone: Mutex::new(TimeZone::UTC),
            })
        }

        /// Moves both clocks on by `secs`.
        pub fn advance(&self, secs: f64) {
            *self.ts.lock().unwrap() += secs;
            *self.mono.lock().unwrap() += secs;
        }

        /// Moves only the wall clock (the monotonic one is what backoff waits on).
        pub fn advance_wall(&self, secs: f64) {
            *self.ts.lock().unwrap() += secs;
        }

        /// Puts the clock in a time zone (UTC to begin with).
        pub fn in_zone(&self, zone: TimeZone) {
            *self.zone.lock().unwrap() = zone;
        }

        pub fn set(&self, ts: f64) {
            *self.ts.lock().unwrap() = ts;
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> f64 {
            *self.ts.lock().unwrap()
        }
        fn mono(&self) -> f64 {
            *self.mono.lock().unwrap()
        }
        fn zone(&self) -> TimeZone {
            self.zone.lock().unwrap().clone()
        }
    }

    /// One request as the fake web saw it.
    #[derive(Debug, Clone)]
    pub struct Seen {
        pub url: String,
        pub headers: Vec<(String, String)>,
        pub max_bytes: usize,
    }

    /// Answers with what the test queued (the last reply repeats), and keeps what was asked.
    pub struct FakeWeb {
        pub seen: Mutex<Vec<Seen>>,
        pub replies: Mutex<std::collections::VecDeque<Result<Vec<u8>, WebError>>>,
        pub repeat: Mutex<Option<Result<Vec<u8>, WebError>>>,
    }

    impl FakeWeb {
        pub fn new() -> std::sync::Arc<Self> {
            std::sync::Arc::new(Self {
                seen: Mutex::default(),
                replies: Mutex::default(),
                repeat: Mutex::default(),
            })
        }

        /// Every request from now on gets this.
        pub fn always(&self, reply: Result<Vec<u8>, WebError>) {
            *self.repeat.lock().unwrap() = Some(reply);
        }

        pub fn queue(&self, reply: Result<Vec<u8>, WebError>) {
            self.replies.lock().unwrap().push_back(reply);
        }

        pub fn calls(&self) -> usize {
            self.seen.lock().unwrap().len()
        }

        pub fn urls(&self) -> Vec<String> {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .map(|s| s.url.clone())
                .collect()
        }
    }

    impl WebGet for FakeWeb {
        fn get(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            max_bytes: usize,
            _timeout: Duration,
        ) -> Result<Vec<u8>, WebError> {
            self.seen.lock().unwrap().push(Seen {
                url: url.to_string(),
                headers: headers
                    .iter()
                    .map(|(n, v)| (n.to_string(), v.to_string()))
                    .collect(),
                max_bytes,
            });
            if let Some(next) = self.replies.lock().unwrap().pop_front() {
                return next;
            }
            self.repeat
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| Err(WebError::Failed("nothing queued".into())))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_starts_ready_waits_the_period_then_doubles_to_the_cap() {
        let mut b = Backoff::new(300.0, 60.0, 900.0);
        assert!(b.ready(0.0));
        b.success(0.0);
        assert!(!b.ready(299.0) && b.ready(300.0));
        assert_eq!(b.failure(300.0), 60.0);
        assert_eq!(b.failure(360.0), 120.0);
        assert_eq!(b.failure(480.0), 240.0);
        assert_eq!(b.failure(720.0), 480.0);
        assert_eq!(b.failure(1200.0), 900.0, "capped");
        assert_eq!(b.failure(2100.0), 900.0);
        assert!(!b.ready(2999.0) && b.ready(3000.0));
        b.success(3000.0);
        assert_eq!(b.failure(3300.0), 60.0, "a success starts the count again");
    }

    #[test]
    fn a_long_run_of_failures_does_not_overflow() {
        let mut b = Backoff::new(0.0, 60.0, 900.0);
        for _ in 0..5000 {
            assert!(b.failure(0.0) <= 900.0);
        }
    }

    #[test]
    fn only_401_and_403_are_a_rejection() {
        assert!(WebError::Status(401).is_rejection());
        assert!(WebError::Status(403).is_rejection());
        assert!(!WebError::Status(429).is_rejection());
        assert!(!WebError::Status(500).is_rejection());
        assert!(!WebError::Failed("401".into()).is_rejection());
    }
}
