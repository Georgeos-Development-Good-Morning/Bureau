//! What the integrations that talk to a web service share: one blocking request, the clock, and
//! the retry cycle (`Tries`): try when due; on success stamp and clear; on a refused credential
//! stop for good and say so once; on a rate limit wait as long as the service says; on any other
//! failure back off and say when the next try is.
//!
//! The service sources (Transit, STM) take a `WebGet` and a `Clock` instead of making requests and
//! reading the time themselves, so their tests run against recorded replies and a clock that
//! moves when the test says. The real `WebGet` is in `bureau-runtime` (`web_http.rs`): the only
//! place a network client is built for these services.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::time::Instant;

use bureau_core::text::{printable, scrub};
use bureau_core::throttle::WarnBudget;
use jiff::tz::TimeZone;

use crate::localtime;

pub use bureau_core::web::{Method, Web, WebError, WebGet, WebReply, WebRequest};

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
    /// Cloudflare's speed test (`internet::SPEED_API`), asked with no credential at all.
    Speedtest,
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

/// When to try again: `period` after a success; after failures, `retry` doubling up to `cap`;
/// never before a hold the service asked for (`hold`) is over, whatever succeeds meanwhile.
/// Starts ready, so the first attempt happens straight away. Times are `Clock::mono` seconds.
#[derive(Debug, Clone)]
pub struct Backoff {
    period: f64,
    retry: f64,
    cap: f64,
    failures: u32,
    next: Option<f64>,
    held_until: f64,
}

impl Backoff {
    pub fn new(period: f64, retry: f64, cap: f64) -> Self {
        Self {
            period,
            retry,
            cap,
            failures: 0,
            next: None,
            held_until: f64::NEG_INFINITY,
        }
    }

    pub fn ready(&self, now: f64) -> bool {
        self.next.is_none_or(|next| now >= next) && now >= self.held_until
    }

    pub(crate) fn wait_seconds(&self, now: f64) -> f64 {
        (self.next.unwrap_or(now).max(self.held_until) - now).max(0.0)
    }

    /// The service asked for `secs` of quiet (a rate limit); returns how long is left of it.
    pub fn hold(&mut self, now: f64, secs: f64) -> f64 {
        self.held_until = self.held_until.max(now + secs.max(0.0));
        self.held_until - now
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

/// Why one try at a web service gave nothing. The text is a status code or the source's own words
/// ("the reply is not JSON"): never a key, a token or an address.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub text: String,
    /// The service refused the credential: nothing is asked again until the companion restarts.
    pub refused: bool,
    /// The service said how long to wait (a rate limit), in seconds.
    pub hold: Option<f64>,
}

impl Failure {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            refused: false,
            hold: None,
        }
    }

    /// A failed request: its status or what went wrong, with `secrets` (a key) taken out; a 401
    /// or a 403 is a refusal.
    pub fn of(e: &WebError, secrets: &[&str]) -> Self {
        Self {
            text: printable(&scrub(&e.to_string(), secrets), 160),
            refused: e.is_rejection(),
            hold: None,
        }
    }

    /// A reply that could not be read as JSON.
    pub fn not_json(e: impl Display) -> Self {
        Self::new(format!(
            "the reply is not JSON ({})",
            printable(&e.to_string(), 80)
        ))
    }

    /// The service refused the credential.
    pub fn refused(text: impl Into<String>) -> Self {
        Self {
            refused: true,
            ..Self::new(text)
        }
    }

    /// A rate limit: no try for `secs`.
    pub fn held(text: impl Into<String>, secs: f64) -> Self {
        Self {
            hold: Some(secs),
            ..Self::new(text)
        }
    }

    /// The same, said of `what` ("departures: HTTP 500").
    pub fn about(mut self, what: &str) -> Self {
        self.text = format!("{what}: {}", self.text);
        self
    }
}

/// A web source's retry cycle, and what it tells of its failures (`Feed::trouble`): it keeps
/// showing what it had and says why it is not getting more. Two steps, so no lock is held across
/// a request: ask `due`, make the request with nothing held, then `settle` what came of it.
/// One per source; its parts (a request, a calendar) each have their own `Backoff`.
pub struct Tries {
    /// Who is speaking, in the log ("Transit").
    service: &'static str,
    /// What to say once the service has refused the credential.
    refused_text: &'static str,
    refused: bool,
    /// Each failing part and why.
    failing: BTreeMap<String, String>,
    warn: WarnBudget,
    /// An ordinary failure is logged at info, not warn (`quietly`).
    quiet: bool,
}

impl Tries {
    pub fn new(service: &'static str, refused_text: &'static str) -> Self {
        Self {
            service,
            refused_text,
            refused: false,
            failing: BTreeMap::new(),
            warn: WarnBudget::default(),
            quiet: false,
        }
    }

    /// Logs an ordinary failure at info: for a service whose failing costs only a nicety (lyrics).
    /// A refusal is still a warning.
    pub fn quietly(mut self) -> Self {
        self.quiet = true;
        self
    }

    /// Whether to try a part now: its backoff says so and the credential was not refused.
    pub fn due(&self, backoff: &Backoff, mono: f64) -> bool {
        !self.refused && backoff.ready(mono)
    }

    /// The credential was refused: nothing is tried again until the companion restarts.
    pub fn is_refused(&self) -> bool {
        self.refused
    }

    /// What a try of `part` came to. Ok: `backoff` waits its period, and the part is no longer
    /// failing. A refusal: no more tries at all, said once in the log. A rate limit: `backoff`
    /// holds as long as asked. Anything else: `backoff` doubles its wait. Each failure is the
    /// part's trouble, with when the next try is.
    pub fn settle<T>(
        &mut self,
        part: &str,
        backoff: &mut Backoff,
        mono: f64,
        result: Result<T, Failure>,
    ) -> Option<T> {
        let f = match result {
            Ok(value) => {
                backoff.success(mono);
                self.failing.remove(part);
                return Some(value);
            }
            Err(f) => f,
        };
        if f.refused {
            if !std::mem::replace(&mut self.refused, true) {
                tracing::warn!("{}: {} ({})", self.service, self.refused_text, f.text);
            }
            return None;
        }
        let wait = match f.hold {
            Some(secs) => backoff.hold(mono, secs),
            None => backoff.failure(mono),
        };
        // A part with no wait of its own is tried again on the feed's next round.
        let next = if wait >= 1.0 {
            format!(" (next try in {} s)", wait as u64)
        } else {
            String::new()
        };
        self.failing
            .insert(part.to_owned(), format!("{}{next}", f.text));
        if self.quiet {
            tracing::info!("{}, {part}: {}{next}", self.service, f.text);
        } else {
            self.warn.warn_from(
                self.service,
                format_args!("{}, {part}: {}{next}", self.service, f.text),
            );
        }
        None
    }

    /// The trouble in a sentence; None when nothing is wrong.
    pub fn text(&self) -> Option<String> {
        if self.refused {
            return Some(self.refused_text.to_owned());
        }
        let mut parts = self.failing.values();
        let first = parts.next()?;
        Some(match parts.count() {
            0 => format!("failing: {first}"),
            more => format!("failing: {first} (and {more} more)"),
        })
    }
}

#[cfg(test)]
pub mod fakes {
    //! A clock the test moves and a web the test fills, shared by the sources' tests.

    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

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

    /// The whole cycle, over a clock the test moves: success, failures backing off, a rate
    /// limit's hold that a success does not shorten, and a refusal that ends it.
    #[test]
    fn tries_settle_each_outcome_and_say_when_the_next_try_is() {
        let clock = fakes::FakeClock::at(0.0);
        let mono = || clock.mono();
        let mut tries = Tries::new(
            "Svc",
            "the key was refused; off until the companion restarts",
        );
        let mut b = Backoff::new(300.0, 60.0, 900.0);
        let mut step = |tries: &mut Tries, r: Result<u8, Failure>| {
            assert!(tries.due(&b, mono()), "due at {}", mono());
            tries.settle("departures", &mut b, mono(), r)
        };
        assert_eq!(step(&mut tries, Ok(1)), Some(1));
        assert_eq!(tries.text(), None);
        clock.advance(300.0);
        let failures = [
            (60, Failure::of(&WebError::Status(500), &[]), "HTTP 500"),
            (120, Failure::not_json("eof"), "the reply is not JSON (eof)"),
        ];
        for (wait, f, text) in failures {
            assert_eq!(step(&mut tries, Err(f)), None);
            assert_eq!(
                tries.text().unwrap(),
                format!("failing: {text} (next try in {wait} s)")
            );
            clock.advance(f64::from(wait));
        }
        // a rate limit: held that long
        assert_eq!(
            step(&mut tries, Err(Failure::held("rate limited", 600.0))),
            None
        );
        assert_eq!(
            tries.text().unwrap(),
            "failing: rate limited (next try in 600 s)"
        );
        clock.advance(600.0);
        assert_eq!(step(&mut tries, Ok(2)), Some(2), "over: asked again");
        // a part with no wait of its own: no "next try"
        let mut other = Backoff::new(0.0, 0.0, 0.0);
        let pulls = Err::<(), _>(Failure::new("HTTP 502").about("pulls"));
        tries.settle("other", &mut other, mono(), pulls);
        assert_eq!(tries.text().unwrap(), "failing: pulls: HTTP 502");
        // refused: nothing is due again
        clock.advance(300.0);
        let refused = Failure::of(&WebError::Status(401), &["secret"]);
        assert!(refused.refused);
        assert_eq!(step(&mut tries, Err(refused)), None);
        assert!(tries.is_refused());
        assert_eq!(
            tries.text().unwrap(),
            "the key was refused; off until the companion restarts"
        );
        clock.advance(10_000.0);
        assert!(!tries.due(&b, mono()));
    }

    /// A rate limit's hold is not cut short by a success meanwhile.
    #[test]
    fn a_hold_outlasts_a_success() {
        let mut b = Backoff::new(0.0, 0.0, 0.0);
        assert_eq!(b.hold(10.0, 600.0), 600.0);
        b.success(20.0);
        assert!(!b.ready(609.0) && b.ready(610.0));
    }

    #[test]
    fn a_failure_never_carries_the_secret() {
        let e = WebError::Failed("bad key abc123 for you".into());
        let f = Failure::of(&e, &["abc123"]);
        assert!(!f.text.contains("abc123"), "{}", f.text);
        assert!(!f.refused);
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
