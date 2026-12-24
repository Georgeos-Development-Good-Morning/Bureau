//! What the board shows about this computer: the model, Python's rounding, and the heartbeat feed.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use bureau_core::feed::{Feed, Payload, Policy, Reading, Round, log_troubles};
use bureau_core::poller::Poller;
use bureau_core::protocol::Welcome;
use serde_json::{Value, json};

/// A source that takes longer than this gives its last numbers instead.
pub const STATS_READ_TIMEOUT: Duration = Duration::from_millis(800);
/// A source silent this long is sent as unknown (null), not as its last numbers.
pub const STATS_STALE: Duration = Duration::from_secs(10);

/// Python's `round(x, 1)`: correctly rounded, ties to even (Rust's `{:.1}` does the same).
pub fn round1(x: f64) -> f64 {
    format!("{x:.1}").parse().unwrap_or(x)
}

/// A sensor reading in °C, or None for the 0 / -273 / 255 some drivers report when they have none.
pub fn plausible_temp(v: f64) -> Option<f64> {
    (v.is_finite() && (1.0..=150.0).contains(&v)).then(|| round1(v))
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Cpu {
    pub load: Option<f64>,
    pub temp: Option<f64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ram {
    pub used_mb: Option<u64>,
    pub total_mb: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Disk {
    pub used_gb: Option<f64>,
    pub total_gb: Option<f64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Net {
    pub up_kbps: Option<f64>,
    pub down_kbps: Option<f64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Gpu {
    pub load: Option<f64>,
    pub vram_used_mb: Option<u64>,
    pub vram_total_mb: Option<u64>,
    pub temp: Option<f64>,
}

/// `Some(section)` = this computer has the section (its capability is advertised); a field
/// inside is `None` when it could not be read just now (sent as null, never 0).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stats {
    pub cpu: Option<Cpu>,
    pub ram: Option<Ram>,
    pub disk: Option<Disk>,
    pub net: Option<Net>,
    pub gpu: Option<Gpu>,
}

impl Stats {
    /// The other's sections replace ours where it has them.
    pub fn merge(&mut self, other: Stats) {
        self.cpu = other.cpu.or(self.cpu);
        self.ram = other.ram.or(self.ram);
        self.disk = other.disk.or(self.disk);
        self.net = other.net.or(self.net);
        self.gpu = other.gpu.or(self.gpu);
    }

    /// The same sections, every value unknown.
    pub fn nulled(&self) -> Stats {
        Stats {
            cpu: self.cpu.map(|_| Cpu::default()),
            ram: self.ram.map(|_| Ram::default()),
            disk: self.disk.map(|_| Disk::default()),
            net: self.net.map(|_| Net::default()),
            gpu: self.gpu.map(|_| Gpu::default()),
        }
    }

    /// The `stats` payload: only the sections this computer has, in the Python order.
    pub fn to_data(&self) -> Payload {
        let mut data = Payload::new();
        let mut put = |key: &str, v: Value| {
            data.insert(key.into(), v);
        };
        if let Some(c) = self.cpu {
            put("cpu", json!({"load": c.load, "temp": c.temp}));
        }
        if let Some(r) = self.ram {
            put("ram", json!({"used_mb": r.used_mb, "total_mb": r.total_mb}));
        }
        if let Some(d) = self.disk {
            put(
                "disk",
                json!({"used_gb": d.used_gb, "total_gb": d.total_gb}),
            );
        }
        if let Some(n) = self.net {
            put(
                "net",
                json!({"up_kbps": n.up_kbps, "down_kbps": n.down_kbps}),
            );
        }
        if let Some(g) = self.gpu {
            put(
                "gpu",
                json!({"load": g.load, "vram_used_mb": g.vram_used_mb, "vram_total_mb": g.vram_total_mb, "temp": g.temp}),
            );
        }
        data
    }
}

/// Percent busy between two (idle, kernel, user) samples; kernel time includes idle time.
pub fn cpu_load(prev: (u64, u64, u64), now: (u64, u64, u64)) -> Option<f64> {
    let idle = now.0.saturating_sub(prev.0);
    let total = now.1.saturating_sub(prev.1) + now.2.saturating_sub(prev.2);
    if total == 0 {
        return None;
    }
    let busy = total.saturating_sub(idle) as f64 / total as f64 * 100.0;
    Some(round1(busy.clamp(0.0, 100.0)))
}

pub fn ram_mb(total_bytes: u64, available_bytes: u64) -> Ram {
    const MB: u64 = 1024 * 1024;
    Ram {
        used_mb: Some(total_bytes.saturating_sub(available_bytes) / MB),
        total_mb: Some(total_bytes / MB),
    }
}

pub fn shape_disk(used_bytes: u64, total_bytes: u64) -> Disk {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    Disk {
        used_gb: Some(round1(used_bytes as f64 / GB)),
        total_gb: Some(round1(total_bytes as f64 / GB)),
    }
}

/// The whole-computer figure out of `\Processor Information(*)\% Processor Utility`'s instances
/// (`0,0`, `0,1`... per core, `_Total` for all). It can pass 100 when the clock runs above base.
pub fn processor_utility(instances: &[(String, f64)]) -> Option<f64> {
    instances
        .iter()
        .find(|(name, _)| name == "_Total")
        .map(|(_, v)| *v)
        .filter(|v| v.is_finite())
        .map(|v| round1(v.clamp(0.0, 100.0)))
}

/// `C:\` out of a path like `C:\Windows`: the system drive to measure.
pub fn drive_root(path: &str) -> Option<String> {
    let mut chars = path.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    (chars.next() == Some(':')).then(|| format!("{letter}:\\"))
}

/// A provider whose read can fail. `from_try` turns it into a `StatsProvider`: a failure is logged
/// once (not every second) and the sections are unknown (null) until a read works again.
pub trait TryProvider: Send + 'static {
    /// For the log, e.g. "cpu".
    fn name(&self) -> &'static str;
    fn capabilities(&self) -> Vec<&'static str>;
    fn try_read(&mut self) -> Result<Stats, String>;
}

struct Settled<T> {
    inner: T,
    failed: bool,
}

impl<T: TryProvider> StatsProvider for Settled<T> {
    fn capabilities(&self) -> Vec<&'static str> {
        self.inner.capabilities()
    }
    fn read(&mut self) -> Stats {
        match self.inner.try_read() {
            Ok(stats) => {
                self.failed = false;
                stats
            }
            Err(e) => {
                if !self.failed {
                    tracing::warn!("{} stats unavailable: {e}", self.inner.name());
                    self.failed = true;
                }
                unknown_for(&self.inner.capabilities())
            }
        }
    }
}

pub fn from_try<T: TryProvider>(provider: T) -> StatsSource {
    StatsSource {
        name: provider.name(),
        provider: Box::new(Settled {
            inner: provider,
            failed: false,
        }),
    }
}

/// Every section the capabilities name, all values unknown.
pub fn unknown_for(caps: &[&str]) -> Stats {
    let has = |c: &str| caps.contains(&c);
    Stats {
        cpu: has("stats.cpu").then(Cpu::default),
        ram: has("stats.ram").then(Ram::default),
        disk: has("stats.disk").then(Disk::default),
        net: has("stats.net").then(Net::default),
        gpu: has("stats.gpu").then(Gpu::default),
    }
}

pub trait StatsProvider: Send {
    fn capabilities(&self) -> Vec<&'static str>;
    fn read(&mut self) -> Stats;
}

pub struct StatsSource {
    pub name: &'static str,
    pub provider: Box<dyn StatsProvider>,
}

struct Part {
    name: &'static str,
    caps: Vec<&'static str>,
    poller: Poller<Stats>,
    last: Stats,
    ok_at: Option<Instant>,
}

type Trouble = Box<dyn Fn(&'static str, Option<&str>) + Send>;

struct Inner {
    parts: Vec<Part>,
    /// A session ended and the parts' threads were let go: the next session starts them again,
    /// and every source reads once, then waits `PRIME_GAP`, before the first message goes out.
    /// (A rate is the change since the previous reading: the first one after a pause would be an
    /// average over the whole pause.)
    resting: bool,
    primed_at: Option<Instant>,
    /// A source still being opened in the background; `settle` adds it once it is ready.
    late: Option<LateSource>,
    now: Box<dyn Fn() -> Instant + Send>,
    trouble: Trouble,
}

/// The heartbeat: every source once a second, never late.
///
/// The sources, their threads and their last numbers live behind a shared handle: cloning a
/// `StatsFeed` gives another feed over the same parts, so a feed that is made again (after a
/// stall, or for a new session) keeps them instead of opening the OS's counters once more.
#[derive(Clone)]
pub struct StatsFeed {
    inner: Arc<Mutex<Inner>>,
}

impl Part {
    /// None for a source with nothing to offer on this computer.
    fn new(s: StatsSource) -> Option<Self> {
        let caps = s.provider.capabilities();
        if caps.is_empty() {
            return None;
        }
        let mut provider = s.provider;
        Some(Part {
            name: s.name,
            caps,
            poller: Poller::new(format!("stats ({})", s.name), move || provider.read()),
            last: Stats::default(),
            ok_at: None,
        })
    }
}

/// A source whose opening is slow (the GPU's counters), probed on a thread of its own while the
/// rest of the program starts up and connects. The capabilities in `hello` are fixed for a
/// session, so `StatsFeed::settle` is what decides whether it is in this session's `hello`.
pub struct LateSource(Arc<(Mutex<Late>, Condvar)>);

enum Late {
    Probing,
    /// The probe finished: `None` when this computer has nothing to offer.
    Done(Option<StatsSource>),
}

impl LateSource {
    /// Starts `probe` on its own thread now.
    pub fn spawn(probe: impl FnOnce() -> Option<StatsSource> + Send + 'static) -> Self {
        let shared = Arc::new((Mutex::new(Late::Probing), Condvar::new()));
        let done = shared.clone();
        let started = std::thread::Builder::new()
            .name("bureau-probe".into())
            .spawn(move || {
                let found = catch_unwind(AssertUnwindSafe(probe)).unwrap_or(None);
                *done.0.lock().unwrap_or_else(|e| e.into_inner()) = Late::Done(found);
                done.1.notify_all();
            });
        if let Err(e) = started {
            tracing::warn!("couldn't start a probe thread: {e}");
            *shared.0.lock().unwrap_or_else(|e| e.into_inner()) = Late::Done(None);
        }
        Self(shared)
    }

    /// Already finished with this answer (for tests, and for a source that is cheap to open).
    pub fn ready(found: Option<StatsSource>) -> Self {
        Self(Arc::new((Mutex::new(Late::Done(found)), Condvar::new())))
    }

    /// Waits up to `limit` for the probe. `None`: still probing. `Some(found)`: it finished
    /// (and the source is handed over: this answers once).
    fn wait(&self, limit: Duration) -> Option<Option<StatsSource>> {
        let (lock, cond) = &*self.0;
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let (mut guard, _) = cond
            .wait_timeout_while(guard, limit, |s| matches!(s, Late::Probing))
            .unwrap_or_else(|e| e.into_inner());
        match std::mem::replace(&mut *guard, Late::Probing) {
            Late::Done(found) => Some(found),
            Late::Probing => None,
        }
    }
}

impl StatsFeed {
    pub fn new(sources: Vec<StatsSource>) -> Self {
        let parts: Vec<Part> = sources.into_iter().filter_map(Part::new).collect();
        Self {
            inner: Arc::new(Mutex::new(Inner {
                parts,
                late: None,
                resting: false,
                primed_at: None,
                now: Box::new(Instant::now),
                trouble: Box::new(log_troubles()),
            })),
        }
    }

    /// Also offers `late`'s source, once its probe has finished: see `settle`.
    pub fn with_late(self, late: LateSource) -> Self {
        self.lock().late = Some(late);
        self
    }

    /// Called before each `hello`: waits up to `limit` for the background probe, and adds its
    /// source if it found one, so that its capability is in this `hello`. If the probe has not
    /// finished by then the session goes without it, and the next `settle` (the next session)
    /// asks again. Blocks: call it on a blocking thread.
    pub fn settle(&self, limit: Duration) {
        // Taken out of the lock while waiting: nothing else waits on the feed's state meanwhile.
        let Some(late) = self.lock().late.take() else {
            return;
        };
        match late.wait(limit) {
            Some(found) => {
                if let Some(part) = found.and_then(Part::new) {
                    self.lock().parts.push(part);
                }
            }
            None => {
                tracing::debug!("a stats source is still starting: not in this hello");
                self.lock().late = Some(late);
            }
        }
    }

    #[cfg(test)]
    fn set_clock(&mut self, now: Box<dyn Fn() -> Instant + Send>) {
        self.lock().now = now;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A panic in a read is caught by the runner; the numbers are still usable.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Feed for StatsFeed {
    fn name(&self) -> &'static str {
        "stats"
    }
    fn label(&self) -> &'static str {
        "This PC"
    }
    fn policy(&self) -> Policy {
        // One second, and not slower, for two rules of the board (the protocol cannot say which
        // page is shown, so the cadence must suit the busiest one):
        // - `stats` is the heartbeat: the board treats the computer as offline after 5 s without
        //   any message (hub_session.c ONLINE_TIMEOUT_MS), and `media` only speaks on change;
        // - every message is one sample of the System page's charts and Home's sparkline
        //   (ui_model.h UI_CHART_POINTS = 60, "last-minute trend", ui_system.c), so a slower
        //   period would stretch that minute.
        // The saving is in the cost of a round instead (cheaper reads, see windows/), and in
        // nothing running between sessions (`end`).
        // With the board's screen dark nobody sees either: every 2 s, which still leaves room for
        // one late message within the 5 s (the board counts such a message as two samples).
        Policy {
            always: true,
            steady: true,
            dark: Some(Duration::from_secs(2)),
            ..Policy::new(Duration::from_secs(1))
        }
    }
    fn capabilities(&self) -> Vec<&'static str> {
        self.lock()
            .parts
            .iter()
            .flat_map(|p| p.caps.iter().copied())
            .collect()
    }
    fn begin(&mut self, _welcome: &Welcome) {
        let mut inner = self.lock();
        if inner.resting {
            inner.resting = false;
            for p in &mut inner.parts {
                p.poller.start(); // the reading to compare the first real one with
            }
            inner.primed_at = Some(Instant::now());
        }
    }
    fn round(&mut self, _round: &Round) -> Result<Reading, String> {
        Ok(Reading::of(Some(self.lock().read())))
    }
    fn end(&mut self) {
        // No board, no readings: the sources' threads end (nothing is polled, nothing is
        // woken) until the next session.
        let mut inner = self.lock();
        for p in &mut inner.parts {
            p.poller.pause();
        }
        inner.resting = true;
        inner.primed_at = None;
    }
}

/// The wait between the reading that primes the rates after a pause and the first real one.
const PRIME_GAP: Duration = Duration::from_millis(300);

impl Inner {
    /// Every source at once, each on its own thread with the same 0.8 s limit. A source that is
    /// slow or broken contributes its last good numbers for 10 s, then unknown; the others are
    /// unaffected. Never fails and returns within the limit.
    fn read(&mut self) -> Payload {
        if let Some(at) = self.primed_at.take() {
            let deadline = Instant::now() + STATS_READ_TIMEOUT;
            for p in &mut self.parts {
                let _ = p.poller.finish(deadline); // thrown away: it only sets the baseline
            }
            std::thread::sleep(PRIME_GAP.saturating_sub(at.elapsed()));
        }
        for p in &mut self.parts {
            p.poller.start();
        }
        let deadline = Instant::now() + STATS_READ_TIMEOUT;
        let now = (self.now)();
        let mut merged = Stats::default();
        for p in &mut self.parts {
            match p.poller.finish(deadline) {
                Ok(s) => {
                    p.last = s;
                    p.ok_at = Some(now);
                    (self.trouble)(p.name, None);
                }
                Err(e) => (self.trouble)(p.name, Some(&e)),
            }
            let stale = p
                .ok_at
                .is_none_or(|t| now.saturating_duration_since(t) > STATS_STALE);
            merged.merge(if stale { p.last.nulled() } else { p.last });
        }
        merged.to_data()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[test]
    fn rounding_is_pythons_round_half_to_even() {
        assert_eq!(round1(0.25), 0.2);
        assert_eq!(round1(0.35), 0.3); // 0.35 is a hair under in binary
        assert_eq!(round1(23.449), 23.4);
        assert_eq!(round1(2.675), 2.7);
    }

    #[test]
    fn temperatures_that_are_placeholders_are_unknown() {
        for bad in [0.0, -273.0, 255.0, 0.5, 151.0, f64::NAN] {
            assert_eq!(plausible_temp(bad), None, "{bad}");
        }
        assert_eq!(plausible_temp(54.04), Some(54.0));
    }

    #[test]
    fn cpu_load_from_time_deltas() {
        assert_eq!(cpu_load((100, 200, 100), (175, 300, 200)), Some(62.5));
        assert_eq!(cpu_load((100, 200, 100), (100, 200, 100)), None);
        assert_eq!(cpu_load((100, 200, 100), (300, 300, 100)), Some(0.0));
    }

    #[test]
    fn unknown_values_are_null_and_missing_sections_are_left_out() {
        let s = Stats {
            cpu: Some(Cpu {
                load: None,
                temp: None,
            }),
            ..Stats::default()
        };
        assert_eq!(
            Value::Object(s.to_data()),
            json!({"cpu": {"load": null, "temp": null}})
        );
    }

    #[test]
    fn nulled_keeps_the_sections_and_forgets_the_numbers() {
        let s = Stats {
            cpu: Some(Cpu {
                load: Some(5.0),
                temp: Some(40.0),
            }),
            gpu: Some(Gpu {
                load: Some(9.0),
                ..Gpu::default()
            }),
            ..Stats::default()
        };
        assert_eq!(
            Value::Object(s.nulled().to_data()),
            json!({"cpu": {"load": null, "temp": null},
                   "gpu": {"load": null, "vram_used_mb": null, "vram_total_mb": null, "temp": null}})
        );
    }

    // ---- StatsFeed: the heartbeat never waits for a bad source ----------------------------

    struct Fake {
        read: Box<dyn FnMut() -> Stats + Send>,
    }
    impl StatsProvider for Fake {
        fn capabilities(&self) -> Vec<&'static str> {
            vec!["stats.cpu"]
        }
        fn read(&mut self) -> Stats {
            (self.read)()
        }
    }
    fn source(read: impl FnMut() -> Stats + Send + 'static) -> StatsSource {
        StatsSource {
            name: "fake",
            provider: Box::new(Fake {
                read: Box::new(read),
            }),
        }
    }
    fn cpu(load: f64) -> Stats {
        Stats {
            cpu: Some(Cpu {
                load: Some(load),
                temp: None,
            }),
            ..Stats::default()
        }
    }

    #[test]
    fn a_slow_source_costs_the_heartbeat_nothing() {
        let n = Arc::new(Mutex::new(0u32));
        let seen = n.clone();
        let mut feed = StatsFeed::new(vec![source(move || {
            let mut n = seen.lock().unwrap();
            *n += 1;
            if *n == 2 {
                std::thread::sleep(Duration::from_millis(1500)); // a wedged driver
                return cpu(6.0);
            }
            cpu(5.0)
        })]);
        let first = feed
            .round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap()
            .unwrap();
        assert_eq!(Value::Object(first)["cpu"]["load"], json!(5.0));
        let t0 = std::time::Instant::now();
        let second = feed
            .round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap()
            .unwrap(); // the slow read: the last good numbers
        assert!(
            t0.elapsed() < Duration::from_millis(1300),
            "{:?}",
            t0.elapsed()
        );
        assert_eq!(Value::Object(second)["cpu"]["load"], json!(5.0));
    }

    #[test]
    fn a_dead_source_goes_unknown_after_10_s() {
        let n = Arc::new(Mutex::new(0u32));
        let seen = n.clone();
        let mut feed = StatsFeed::new(vec![source(move || {
            let mut n = seen.lock().unwrap();
            *n += 1;
            assert!(*n == 1, "broken after the first read");
            cpu(5.0)
        })]);
        let clock = Arc::new(Mutex::new(std::time::Instant::now()));
        let c = clock.clone();
        feed.set_clock(Box::new(move || *c.lock().unwrap()));
        assert_eq!(
            Value::Object(
                feed.round(&bureau_core::feed::Round::default())
                    .map(|r| r.message)
                    .unwrap()
                    .unwrap()
            )["cpu"]["load"],
            json!(5.0)
        );
        // the source fails now, but its last numbers still count for 10 s
        assert_eq!(
            Value::Object(
                feed.round(&bureau_core::feed::Round::default())
                    .map(|r| r.message)
                    .unwrap()
                    .unwrap()
            )["cpu"]["load"],
            json!(5.0)
        );
        *clock.lock().unwrap() += Duration::from_secs(11);
        assert_eq!(
            Value::Object(
                feed.round(&bureau_core::feed::Round::default())
                    .map(|r| r.message)
                    .unwrap()
                    .unwrap()
            ),
            json!({"cpu": {"load": null, "temp": null}})
        );
    }

    #[test]
    fn sources_are_merged_and_advertised() {
        let gpu = Stats {
            gpu: Some(Gpu {
                load: Some(61.0),
                ..Gpu::default()
            }),
            ..Stats::default()
        };
        let mut feed = StatsFeed::new(vec![source(|| cpu(1.0)), source(move || gpu)]);
        assert_eq!(feed.capabilities(), vec!["stats.cpu", "stats.cpu"]);
        let data = Value::Object(
            feed.round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap()
                .unwrap(),
        );
        assert_eq!(data["cpu"]["load"], json!(1.0));
        assert_eq!(data["gpu"]["load"], json!(61.0));
        assert!(feed.policy().always && feed.policy().steady);
        // Half the messages in the dark, and still two within the board's 5 s.
        assert_eq!(feed.policy().period, Duration::from_secs(1));
        assert_eq!(feed.policy().dark, Some(Duration::from_secs(2)));
    }

    #[test]
    fn a_cloned_feed_shares_the_sources() {
        let reads = Arc::new(Mutex::new(0u32));
        let seen = reads.clone();
        let one = StatsFeed::new(vec![source(move || {
            *seen.lock().unwrap() += 1;
            cpu(2.0)
        })]);
        let (mut a, mut b) = (one.clone(), one);
        assert_eq!(a.capabilities(), b.capabilities());
        a.round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap();
        b.round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap();
        assert_eq!(
            *reads.lock().unwrap(),
            2,
            "one source (and thread), read by both"
        );
    }

    fn threads_running(feed: &StatsFeed) -> usize {
        feed.lock()
            .parts
            .iter()
            .filter(|p| p.poller.is_running())
            .count()
    }

    #[test]
    fn the_sources_are_not_polled_between_sessions_and_resume_with_a_baseline() {
        let reads = Arc::new(Mutex::new(0u32));
        let seen = reads.clone();
        let mut feed = StatsFeed::new(vec![source(move || {
            *seen.lock().unwrap() += 1;
            cpu(3.0)
        })]);
        let welcome = Welcome {
            firmware: None,
            art_max: None,
            screen_on: true,
            trial: None,
        };
        // a first session: no baseline round (the sources prime themselves when opened)
        feed.begin(&welcome);
        assert_eq!(
            Value::Object(
                feed.round(&bureau_core::feed::Round::default())
                    .map(|r| r.message)
                    .unwrap()
                    .unwrap()
            )["cpu"]["load"],
            json!(3.0)
        );
        assert_eq!(*reads.lock().unwrap(), 1);
        assert_eq!(threads_running(&feed), 1);
        // the session ends: the thread goes and nothing is read
        feed.end();
        assert_eq!(threads_running(&feed), 0);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(
            *reads.lock().unwrap(),
            1,
            "nothing polls while disconnected"
        );
        // the next session: one reading for the baseline, then the real first one
        feed.begin(&welcome);
        assert_eq!(
            Value::Object(
                feed.round(&bureau_core::feed::Round::default())
                    .map(|r| r.message)
                    .unwrap()
                    .unwrap()
            )["cpu"]["load"],
            json!(3.0)
        );
        assert_eq!(*reads.lock().unwrap(), 3, "baseline + first reading");
        assert_eq!(threads_running(&feed), 1);
        // and from then on it is one reading a round again
        feed.round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap();
        assert_eq!(*reads.lock().unwrap(), 4);
    }

    fn gpu_source() -> StatsSource {
        source(|| Stats {
            gpu: Some(Gpu {
                load: Some(40.0),
                ..Gpu::default()
            }),
            ..Stats::default()
        })
    }

    #[test]
    fn a_late_source_that_is_ready_joins_the_capabilities_before_hello() {
        let feed = StatsFeed::new(vec![source(|| cpu(1.0))])
            .with_late(LateSource::ready(Some(gpu_source())));
        assert_eq!(feed.capabilities(), vec!["stats.cpu"], "not before settle");
        feed.settle(Duration::from_secs(1));
        assert_eq!(feed.capabilities().len(), 2, "its capability joined");
        // and it is read like the others
        let mut f = feed.clone();
        let data = Value::Object(
            f.round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap()
                .unwrap(),
        );
        assert_eq!(data["gpu"]["load"], json!(40.0));
        // settling again changes nothing
        feed.settle(Duration::from_millis(10));
        assert_eq!(feed.capabilities().len(), 2);
    }

    #[test]
    fn a_late_source_that_found_nothing_adds_nothing() {
        let feed = StatsFeed::new(vec![source(|| cpu(1.0))]).with_late(LateSource::ready(None));
        feed.settle(Duration::from_secs(1));
        assert_eq!(feed.capabilities(), vec!["stats.cpu"]);
    }

    #[test]
    fn a_slow_probe_does_not_hold_up_hello_and_is_offered_at_the_next_one() {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let late = LateSource::spawn(move || {
            let _ = wait.recv();
            Some(gpu_source())
        });
        let feed = StatsFeed::new(vec![source(|| cpu(1.0))]).with_late(late);
        let started = Instant::now();
        feed.settle(Duration::from_millis(100));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(
            feed.capabilities(),
            vec!["stats.cpu"],
            "this session goes without"
        );
        release.send(()).unwrap();
        feed.settle(Duration::from_secs(5)); // the next session
        assert_eq!(feed.capabilities().len(), 2);
    }

    #[test]
    fn a_probe_that_panics_offers_nothing() {
        let feed = StatsFeed::new(vec![source(|| cpu(1.0))]).with_late(LateSource::spawn(|| {
            panic!("deliberate panic in a test probe")
        }));
        feed.settle(Duration::from_secs(5));
        assert_eq!(feed.capabilities(), vec!["stats.cpu"]);
    }

    #[test]
    fn nothing_to_read_is_an_empty_heartbeat() {
        let mut feed = StatsFeed::new(vec![]);
        assert!(
            feed.round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn processor_utility_takes_the_total_and_clamps_turbo_readings() {
        let inst = |v: f64| vec![("0,0".to_string(), 5.0), ("_Total".to_string(), v)];
        assert_eq!(processor_utility(&inst(23.46)), Some(23.5));
        assert_eq!(processor_utility(&inst(117.0)), Some(100.0));
        assert_eq!(processor_utility(&inst(f64::NAN)), None);
        assert_eq!(processor_utility(&[("0,0".to_string(), 5.0)]), None);
        assert_eq!(processor_utility(&[]), None);
    }

    #[test]
    fn the_system_drive_root() {
        assert_eq!(drive_root(r"C:\Windows"), Some(r"C:\".into()));
        assert_eq!(drive_root(r"d:\x"), Some(r"d:\".into()));
        assert_eq!(drive_root(r"\\server\share"), None);
        assert_eq!(drive_root(""), None);
    }

    #[test]
    fn disk_rounds_as_python_and_never_goes_negative() {
        let gib = 1u64 << 30;
        let d = shape_disk(413 * gib, 954 * gib);
        assert_eq!((d.used_gb, d.total_gb), (Some(413.0), Some(954.0)));
        // 1.25 GiB is an exact tie: Python's round gives 1.2.
        assert_eq!(shape_disk(gib + gib / 4, 2 * gib).used_gb, Some(1.2));
    }

    #[test]
    fn ram_is_floored_not_rounded() {
        assert_eq!(ram_mb(4 << 20, (4 << 20) - (3 << 19)).used_mb, Some(1));
    }

    /// A provider that can fail turns into unknown sections, once logged, and recovers.
    #[test]
    fn a_failing_try_provider_is_unknown_until_it_works_again() {
        struct Flaky(u32);
        impl TryProvider for Flaky {
            fn name(&self) -> &'static str {
                "flaky"
            }
            fn capabilities(&self) -> Vec<&'static str> {
                vec!["stats.disk"]
            }
            fn try_read(&mut self) -> Result<Stats, String> {
                self.0 += 1;
                if self.0 == 2 {
                    return Err("denied".into());
                }
                Ok(Stats {
                    disk: Some(shape_disk(1 << 30, 2 << 30)),
                    ..Stats::default()
                })
            }
        }
        let mut s = from_try(Flaky(0));
        assert_eq!(s.provider.read().disk.unwrap().used_gb, Some(1.0));
        assert_eq!(
            s.provider.read().disk,
            Some(Disk::default()),
            "unknown, never 0"
        );
        assert_eq!(s.provider.read().disk.unwrap().used_gb, Some(1.0));
    }

    /// The ranges the mock board and PROTOCOL.md hold a known value to.
    pub(crate) fn assert_valid(data: &Payload) {
        type Fields<'a> = &'a [(&'a str, f64, Option<f64>)];
        let table: [(&str, Fields); 5] = [
            (
                "cpu",
                &[("load", 0.0, Some(100.0)), ("temp", -100.0, Some(1000.0))],
            ),
            ("ram", &[("used_mb", 0.0, None), ("total_mb", 0.0, None)]),
            (
                "gpu",
                &[
                    ("load", 0.0, Some(100.0)),
                    ("temp", -100.0, Some(1000.0)),
                    ("vram_used_mb", 0.0, None),
                    ("vram_total_mb", 0.0, None),
                ],
            ),
            ("disk", &[("used_gb", 0.0, None), ("total_gb", 0.0, None)]),
            ("net", &[("up_kbps", 0.0, None), ("down_kbps", 0.0, None)]),
        ];
        for (name, fields) in table {
            let Some(section) = data.get(name) else {
                continue;
            };
            for &(key, low, high) in fields {
                match section.get(key) {
                    None | Some(Value::Null) => {}
                    Some(v) => {
                        let n = v
                            .as_f64()
                            .unwrap_or_else(|| panic!("{name}.{key} is not a number: {v}"));
                        assert!(
                            n.is_finite() && n >= low && high.is_none_or(|h| n <= h),
                            "{name}.{key} = {n}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_full_payload_has_every_value_in_protocol_range() {
        let s = Stats {
            cpu: Some(Cpu {
                load: Some(23.4),
                temp: None,
            }),
            ram: Some(ram_mb(32 << 30, 18 << 30)),
            gpu: Some(Gpu {
                load: Some(61.0),
                vram_used_mb: Some(3100),
                vram_total_mb: Some(8192),
                temp: plausible_temp(62.0),
            }),
            disk: Some(shape_disk(413 << 30, 954 << 30)),
            net: Some(Net {
                up_kbps: Some(120.4),
                down_kbps: Some(2311.9),
            }),
        };
        assert_eq!(s.to_data().len(), 5);
        assert_valid(&s.to_data());
        assert_valid(&s.nulled().to_data());
    }
}
