//! The internet connection, for the System page's Internet view (`internet`): how long a
//! connection takes, how steady it is, how many fail, since when it is up, the data used today
//! and this month, and a speed test when the board asks for one.
//!
//! One sample every 5 s: a TCP connection to a public resolver, opened and closed, nothing sent
//! (`Reach`; the door is bureau-runtime's `reach_tcp`). Sampling goes on while the board's screen
//! is dark, so that the history has no hole; only the sending waits. The speed test moves data
//! (`SPEED_API`, at most about 40 MB) and runs only when asked.
//!
//! The data used is what this computer's own network cards count, so traffic inside the home
//! network is in it. The totals are kept in `internet-usage.json` in the config folder: two dates,
//! two totals and the counters they were last read at, nothing about where the traffic went.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bureau_core::feed::{Feed, Payload, Policy, Reading, Round};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::localtime::Wall;
use crate::net::{ByteCounters, Counters};
use crate::round1;
use crate::web::{Clock, Method, WebGet, WebRequest};

/// Opens and closes one connection to the internet.
pub trait Reach: Send + Sync {
    /// How long the connection took to open; None when none did. Blocking, bounded by the door.
    fn connect(&self) -> Option<Duration>;
}

/// Cloudflare's speed test: the service of `Service::Speedtest`.
pub const SPEED_API: &str = "https://speed.cloudflare.com";

/// The board's graph: five minutes.
const SAMPLES: usize = 60;
const PERIOD: Duration = Duration::from_secs(5);
/// Two reads closer than this (a refresh after an action) share one sample.
const MIN_GAP_S: f64 = 4.0;
/// After a longer silence (the computer slept, the board was away) the history is another time's.
const STALE_GAP_S: f64 = 60.0;
/// This many failures in a row are "offline": one lost packet is not.
const OFFLINE_AFTER: u32 = 3;
/// The latency shown is the median of this many.
const LATENCY_OF: usize = 5;
/// How often the totals are written to disk.
const SAVE_EVERY_S: f64 = 60.0;
/// Between two speed tests.
const TEST_GAP_S: f64 = 60.0;

/// What a speed test measured.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Speed {
    pub down_mbps: f64,
    pub up_mbps: f64,
    pub ping_ms: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Test {
    #[default]
    Idle,
    Running,
    Failed,
}

/// A time the connection was down: when it ended (`Clock::mono`) and how long it lasted.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Outage {
    ended: f64,
    for_s: f64,
}

/// Samples and what they say. Times are `Clock::mono` seconds.
#[derive(Debug, Default)]
struct Line {
    /// Milliseconds, None for a connection that failed; oldest first.
    samples: VecDeque<Option<f64>>,
    last: Option<f64>,
    online: Option<bool>,
    since: f64,
    failures: u32,
    first_failure: f64,
    last_drop: Option<Outage>,
}

impl Line {
    fn due(&self, now: f64) -> bool {
        self.last.is_none_or(|last| now - last >= MIN_GAP_S)
    }

    fn add(&mut self, now: f64, took: Option<Duration>) {
        if self.last.is_some_and(|last| now - last > STALE_GAP_S) {
            // Nobody looked meanwhile: neither "up since" nor the graph may span that hole.
            *self = Self {
                last_drop: self.last_drop,
                ..Self::default()
            };
        }
        self.last = Some(now);
        if self.samples.len() == SAMPLES {
            self.samples.pop_front();
        }
        self.samples
            .push_back(took.map(|t| t.as_secs_f64() * 1000.0));
        if took.is_some() {
            if self.online == Some(false) {
                self.last_drop = Some(Outage {
                    ended: now,
                    for_s: now - self.since,
                });
            }
            if self.online != Some(true) {
                self.since = now;
            }
            self.online = Some(true);
            self.failures = 0;
        } else {
            if self.failures == 0 {
                self.first_failure = now;
            }
            self.failures += 1;
            if self.failures >= OFFLINE_AFTER && self.online != Some(false) {
                self.online = Some(false);
                self.since = self.first_failure;
            }
        }
    }

    fn good(&self) -> Vec<f64> {
        self.samples.iter().flatten().copied().collect()
    }

    /// The median of the last few; None while offline (an old number would look current).
    fn latency(&self) -> Option<f64> {
        if self.online != Some(true) {
            return None;
        }
        let good = self.good();
        median(&good[good.len().saturating_sub(LATENCY_OF)..])
    }

    /// The mean change from one good sample to the next.
    fn jitter(&self) -> Option<f64> {
        let good = self.good();
        if self.online != Some(true) || good.len() < 2 {
            return None;
        }
        let sum: f64 = good.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
        Some(sum / (good.len() - 1) as f64)
    }

    fn loss_pct(&self) -> Option<f64> {
        let lost = self.samples.iter().filter(|s| s.is_none()).count();
        (!self.samples.is_empty()).then(|| lost as f64 * 100.0 / self.samples.len() as f64)
    }
}

fn median(values: &[f64]) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted.get(sorted.len().checked_sub(1)? / 2).copied()
}

/// The bytes used, as kept on disk.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Usage {
    /// "2026-12-16" and "2026-12", on this computer's clock.
    day: String,
    month: String,
    day_bytes: u64,
    month_bytes: u64,
    /// The counters the totals were last brought up to.
    counters: Counters,
}

impl Usage {
    /// Adds what moved since the last reading. The first reading of a day (or a month) starts it
    /// at zero: how much of what moved since the last one was before midnight is not known. A
    /// counter that went down (the computer restarted) and a new card only start counting here.
    fn add(&mut self, now: Counters, day: String, month: String) {
        let moved: u64 = now
            .iter()
            .filter_map(|(id, &(rx, tx))| {
                let &(was_rx, was_tx) = self.counters.get(id)?;
                Some(
                    rx.checked_sub(was_rx)?
                        .saturating_add(tx.checked_sub(was_tx)?),
                )
            })
            .fold(0, u64::saturating_add);
        self.day_bytes = if day == self.day {
            self.day_bytes.saturating_add(moved)
        } else {
            0
        };
        self.month_bytes = if month == self.month {
            self.month_bytes.saturating_add(moved)
        } else {
            0
        };
        self.day = day;
        self.month = month;
        // Merged, not replaced: a card that is down for a minute keeps its place.
        self.counters.extend(now);
    }
}

#[derive(Default)]
struct State {
    line: Line,
    /// None until the file was looked for, and where the counters can't be read.
    usage: Option<Usage>,
    saved: Option<f64>,
    test: Test,
    test_started: Option<f64>,
    speed: Option<(Speed, f64)>,
}

/// What is known about the connection. Outlives the sessions: a board that reconnects finds the
/// history, the last test and the pause between tests as they were.
pub struct InternetMonitor {
    reach: Arc<dyn Reach>,
    counters: Option<Arc<dyn ByteCounters>>,
    clock: Arc<dyn Clock>,
    usage_file: PathBuf,
    state: Mutex<State>,
}

impl InternetMonitor {
    pub fn new(
        reach: Arc<dyn Reach>,
        counters: Option<Arc<dyn ByteCounters>>,
        clock: Arc<dyn Clock>,
        usage_file: PathBuf,
    ) -> Self {
        Self {
            reach,
            counters,
            clock,
            usage_file,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One round: a sample when one is due, and the byte counters. Not during a speed test, whose
    /// own traffic would show as a bad connection.
    fn sample(&self) {
        let due = {
            let s = self.state();
            s.test != Test::Running && s.line.due(self.clock.mono())
        };
        if due {
            let took = self.reach.connect(); // not under the lock: up to seconds
            let now = self.clock.mono();
            let mut s = self.state();
            if s.test != Test::Running {
                s.line.add(now, took);
            }
        }
        self.count_bytes();
    }

    fn count_bytes(&self) {
        let Some(now) = self.counters.as_ref().and_then(|c| c.read()) else {
            return;
        };
        let wall = Wall::at(self.clock.now(), &self.clock.zone());
        let month = wall.month_key();
        let day = format!("{month}-{:02}", wall.day);
        let mono = self.clock.mono();
        let to_save = {
            let mut s = self.state();
            let usage = s.usage.get_or_insert_with(|| self.load());
            usage.add(now, day, month);
            let usage = usage.clone();
            if s.saved.is_some_and(|at| mono - at < SAVE_EVERY_S) {
                return;
            }
            s.saved = Some(mono);
            usage
        };
        self.save(&to_save);
    }

    /// The kept totals; none (a first run, a damaged file) starts from zero.
    fn load(&self) -> Usage {
        std::fs::read(&self.usage_file)
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, usage: &Usage) {
        let written = serde_json::to_vec(usage)
            .map_err(std::io::Error::other)
            .and_then(|data| {
                bureau_core::atomic::refuse_link(&self.usage_file)?;
                bureau_core::atomic::write(&self.usage_file, &data)
            });
        if let Err(e) = written {
            tracing::debug!("the data totals were not saved: {}", e.kind());
        }
    }

    /// Marks a speed test as started; false while one runs or just ran.
    pub fn start_test(&self) -> bool {
        let now = self.clock.mono();
        let mut s = self.state();
        if s.test == Test::Running || s.test_started.is_some_and(|at| now - at < TEST_GAP_S) {
            return false;
        }
        s.test = Test::Running;
        s.test_started = Some(now);
        true
    }

    /// How the test ended; a failed one keeps the last result.
    pub fn finish_test(&self, result: Option<Speed>) {
        let now = self.clock.mono();
        let mut s = self.state();
        match result {
            Some(speed) => {
                s.speed = Some((speed, now));
                s.test = Test::Idle;
            }
            None => s.test = Test::Failed,
        }
    }

    /// The `internet` message.
    fn payload(&self) -> Payload {
        let now = self.clock.mono();
        let s = self.state();
        let ms = |v: Option<f64>| v.map(round1);
        let ago = |at: f64| (now - at).max(0.0) as u64;
        let mb = |bytes: u64| round1(bytes as f64 / 1e6);
        let hist: Vec<Value> = s
            .line
            .samples
            .iter()
            .map(|v| {
                v.map_or(
                    Value::Null,
                    |ms| json!(ms.round().clamp(0.0, 9999.0) as u32),
                )
            })
            .collect();
        let mut data = json!({
            "online": s.line.online,
            "latency_ms": ms(s.line.latency()),
            "jitter_ms": ms(s.line.jitter()),
            "loss_pct": ms(s.line.loss_pct()),
            "hist": hist,
            "since_s": s.line.online.map(|_| ago(s.line.since)),
            "last_drop": s.line.last_drop.map(|d| json!({
                "ago_s": ago(d.ended),
                "for_s": d.for_s.max(0.0) as u64,
            })),
            "today_mb": s.usage.as_ref().map(|u| mb(u.day_bytes)),
            "month_mb": s.usage.as_ref().map(|u| mb(u.month_bytes)),
            "speed": s.speed.map(|(v, at)| json!({
                "down_mbps": round1(v.down_mbps),
                "up_mbps": round1(v.up_mbps),
                "ping_ms": round1(v.ping_ms),
                "age_s": ago(at),
            })),
        });
        match s.test {
            Test::Idle => {}
            Test::Running => data["test"] = "running".into(),
            Test::Failed => data["test"] = "failed".into(),
        }
        match data {
            Value::Object(map) => map,
            _ => Payload::new(),
        }
    }
}

/// Sends `internet` every 5 s while the board's screen is lit.
pub struct InternetFeed {
    monitor: Arc<InternetMonitor>,
}

impl InternetFeed {
    pub fn new(monitor: Arc<InternetMonitor>) -> Self {
        Self { monitor }
    }
}

impl Feed for InternetFeed {
    fn name(&self) -> &'static str {
        "internet"
    }

    fn label(&self) -> &'static str {
        "Internet"
    }

    fn policy(&self) -> Policy {
        Policy {
            always: true, // the board ages it
            steady: true,
            internet: true,
            ..Policy::new(PERIOD)
        }
    }

    fn capabilities(&self) -> Vec<&'static str> {
        vec!["internet"]
    }

    fn round(&mut self, round: &Round) -> Result<Reading, String> {
        self.monitor.sample();
        Ok(Reading::of(round.lit.then(|| self.monitor.payload())))
    }
}

/// One transfer of the speed test may take this long.
const TRANSFER_LIMIT: Duration = Duration::from_secs(30);
const PING_LIMIT: Duration = Duration::from_secs(5);
const PINGS: usize = 5;
/// A first, small transfer; the big one only follows when that was quick, so a slow or metered
/// line is not asked for 35 MB.
const DOWN: [usize; 2] = [2_000_000, 25_000_000];
const UP: [usize; 2] = [1_000_000, 10_000_000];
const QUICK_S: f64 = 1.0;

/// Measures the connection's speed against `SPEED_API`. Blocking, for up to two minutes. The
/// reason of a failure never carries an address.
pub fn speed_test(web: &dyn WebGet, clock: &dyn Clock) -> Result<Speed, String> {
    let timed = |method, url: &str, body: Option<&[u8]>, max_bytes, timeout| {
        let start = clock.mono();
        let got = web
            .call(&WebRequest {
                method,
                url,
                headers: &[],
                body,
                max_bytes,
                timeout,
            })
            .and_then(|r| r.into_body())
            .map_err(|e| e.to_string())?;
        Ok::<_, String>((clock.mono() - start, got.len()))
    };

    let mut pings = Vec::new();
    for _ in 0..PINGS {
        let url = format!("{SPEED_API}/__down?bytes=0");
        pings.push(timed(Method::Get, &url, None, 1024, PING_LIMIT)?.0);
    }
    // The first one opened the connection (TCP, TLS): not a round trip.
    let ping = median(&pings[1..]).unwrap_or(0.0);

    let mbps = |bytes: usize, took: f64| bytes as f64 * 8.0 / 1e6 / (took - ping).max(1e-3);

    let mut down = 0.0;
    for bytes in DOWN {
        let url = format!("{SPEED_API}/__down?bytes={bytes}");
        let (took, got) = timed(Method::Get, &url, None, bytes, TRANSFER_LIMIT)?;
        if got != bytes {
            return Err("the speed test's answer was cut short".into());
        }
        down = mbps(bytes, took);
        if took > QUICK_S {
            break;
        }
    }
    let mut up = 0.0;
    for bytes in UP {
        let url = format!("{SPEED_API}/__up");
        let body = vec![0u8; bytes];
        let (took, _) = timed(Method::Post, &url, Some(&body), 4096, TRANSFER_LIMIT)?;
        up = mbps(bytes, took);
        if took > QUICK_S {
            break;
        }
    }
    Ok(Speed {
        down_mbps: down,
        up_mbps: up,
        ping_ms: ping * 1000.0,
    })
}

#[cfg(test)]
mod tests;
