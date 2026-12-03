//! What the companion reads from this computer, through the OS's own API.
//!
//! A value this computer can't measure is `null`, never 0: the board shows "—" for null, while
//! a 0 would look like a real reading. Each source is read on its own thread with its own time
//! limit, so a slow or failing one never stalls the 1 s heartbeat or the other sources.

use std::time::{Duration, Instant};

use bureau_core::feed::{Feed, Payload, Policy, Troubles};
use bureau_core::reconnect::Level;
use serde_json::{Map, Value, json};

pub mod gpu;
pub mod net;
pub mod poll;
#[cfg(windows)]
pub mod win;

use poll::{Polled, Poller};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Cpu {
    pub load: Option<f64>,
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

/// One round of readings. A section is `Some` only if this computer (or this source) has it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stats {
    pub cpu: Option<Cpu>,
    pub ram: Option<Ram>,
    pub gpu: Option<Gpu>,
    pub disk: Option<Disk>,
    pub net: Option<Net>,
}

impl Stats {
    /// The `stats` payload: only the sections this computer has; unknown values as null.
    pub fn to_data(&self) -> Map<String, Value> {
        let mut data = Map::new();
        if let Some(c) = self.cpu {
            data.insert("cpu".into(), json!({"load": c.load, "temp": null}));
        }
        if let Some(r) = self.ram {
            data.insert(
                "ram".into(),
                json!({"used_mb": r.used_mb, "total_mb": r.total_mb}),
            );
        }
        if let Some(g) = self.gpu {
            data.insert(
                "gpu".into(),
                json!({"load": g.load, "vram_used_mb": g.vram_used_mb,
                       "vram_total_mb": g.vram_total_mb, "temp": g.temp}),
            );
        }
        if let Some(d) = self.disk {
            data.insert(
                "disk".into(),
                json!({"used_gb": d.used_gb, "total_gb": d.total_gb}),
            );
        }
        if let Some(n) = self.net {
            data.insert(
                "net".into(),
                json!({"up_kbps": n.up_kbps, "down_kbps": n.down_kbps}),
            );
        }
        data
    }

    /// Takes the sections `other` has.
    pub fn merge(&mut self, other: &Stats) {
        self.cpu = other.cpu.or(self.cpu);
        self.ram = other.ram.or(self.ram);
        self.gpu = other.gpu.or(self.gpu);
        self.disk = other.disk.or(self.disk);
        self.net = other.net.or(self.net);
    }

    /// The same sections with every value unknown (feeds.py `_null_like`).
    pub fn unknown_like(&self) -> Stats {
        Stats {
            cpu: self.cpu.map(|_| Cpu::default()),
            ram: self.ram.map(|_| Ram::default()),
            gpu: self.gpu.map(|_| Gpu::default()),
            disk: self.disk.map(|_| Disk::default()),
            net: self.net.map(|_| Net::default()),
        }
    }
}

/// One thing read from this computer (a section of `stats`).
pub trait StatsSource: Send + 'static {
    /// For the log, e.g. "stats (disk)".
    fn name(&self) -> &'static str;
    /// The capabilities this source provides; empty when it has nothing here.
    fn capabilities(&self) -> Vec<&'static str>;
    /// Blocking. An error makes the section unknown until the next good read.
    fn read(&mut self) -> Result<Stats, String>;
}

/// Rounds to one decimal exactly as Python's `round(x, 1)`: the exact binary value, ties to even.
pub fn round1(x: f64) -> f64 {
    format!("{x:.1}").parse().unwrap_or(x)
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

/// The whole-computer figure out of `\Processor Information(*)\% Processor Utility`'s instances
/// (`0,0`, `0,1`… per core, `_Total` for all). It can pass 100 when the clock runs above base.
pub fn processor_utility(instances: &[(String, f64)]) -> Option<f64> {
    instances
        .iter()
        .find(|(name, _)| name == "_Total")
        .map(|(_, v)| *v)
        .filter(|v| v.is_finite())
        .map(|v| round1(v.clamp(0.0, 100.0)))
}

pub fn ram_mb(total_bytes: u64, available_bytes: u64) -> Ram {
    const MB: u64 = 1024 * 1024;
    Ram {
        used_mb: Some(total_bytes.saturating_sub(available_bytes) / MB),
        total_mb: Some(total_bytes / MB),
    }
}

/// Disk use in GB (GiB, as psutil): `used` is total minus free.
pub fn disk_gb(total_bytes: u64, free_bytes: u64) -> Disk {
    const GB: f64 = (1u64 << 30) as f64;
    Disk {
        used_gb: Some(round1(total_bytes.saturating_sub(free_bytes) as f64 / GB)),
        total_gb: Some(round1(total_bytes as f64 / GB)),
    }
}

/// A temperature in °C, or None for the 0 / garbage some drivers report when they have no sensor.
pub fn plausible_temp(celsius: f64) -> Option<f64> {
    (celsius.is_finite() && (1.0..=150.0).contains(&celsius)).then(|| round1(celsius))
}

/// `C:\` out of a path like `C:\Windows`: the system drive to measure.
pub fn drive_root(path: &str) -> Option<String> {
    let mut chars = path.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    (chars.next() == Some(':')).then(|| format!("{letter}:\\"))
}

/// This OS's stats sources (nothing yet off Windows, so nothing is advertised there).
pub fn system_sources() -> Vec<Box<dyn StatsSource>> {
    #[cfg(windows)]
    {
        win::sources()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// How long the heartbeat waits for the sources in a round (feeds.py `STATS_READ_TIMEOUT_S`).
pub const READ_TIMEOUT: Duration = Duration::from_millis(800);
/// A source silent this long is sent as unknown (null), not as its last numbers.
pub const STALE: Duration = Duration::from_secs(10);

struct Slot {
    name: &'static str,
    caps: Vec<&'static str>,
    poller: Poller<Stats>,
    /// What this source's sections look like with nothing known.
    unknown: Stats,
    last: Option<Stats>,
    /// When `last` was fresh (or when the feed began, until the first answer).
    fresh_at: Instant,
}

/// The heartbeat: every source once a second, never late.
pub struct StatsFeed {
    slots: Vec<Slot>,
    read_timeout: Duration,
    stale: Duration,
    troubles: Troubles,
}

impl StatsFeed {
    pub fn new(sources: Vec<Box<dyn StatsSource>>) -> Self {
        Self::with_limits(sources, READ_TIMEOUT, STALE)
    }

    pub fn with_limits(
        sources: Vec<Box<dyn StatsSource>>,
        read_timeout: Duration,
        stale: Duration,
    ) -> Self {
        let mut slots = Vec::new();
        for mut source in sources {
            let caps = source.capabilities();
            if caps.is_empty() {
                continue;
            }
            let name = source.name();
            match Poller::spawn(name, move || source.read()) {
                Ok(poller) => slots.push(Slot {
                    name,
                    unknown: unknown_for(&caps),
                    caps,
                    poller,
                    last: None,
                    fresh_at: Instant::now(),
                }),
                Err(e) => tracing::warn!("stats ({name}) can't start: {e}"),
            }
        }
        Self {
            slots,
            read_timeout,
            stale,
            troubles: Troubles::default(),
        }
    }

    /// Every source at once, each with the same time limit. A source that is slow or broken
    /// contributes its last good numbers for `stale`, then unknown (null); the others are
    /// unaffected. Returns within the read timeout.
    pub fn read_stats(&mut self) -> Stats {
        let start = Instant::now();
        let deadline = start + self.read_timeout;
        for slot in &mut self.slots {
            slot.poller.start();
        }
        let mut out = Stats::default();
        for slot in &mut self.slots {
            let problem = match slot.poller.finish(deadline) {
                Polled::Done(stats) => {
                    slot.last = Some(stats);
                    slot.fresh_at = Instant::now();
                    None
                }
                // The source said it can't: unknown at once, as a failing section always was.
                Polled::Failed(e) => {
                    slot.last = Some(slot.unknown);
                    slot.fresh_at = Instant::now();
                    Some(e)
                }
                Polled::TimedOut => Some(format!(
                    "took longer than {:.1} s",
                    self.read_timeout.as_secs_f64()
                )),
            };
            report(&mut self.troubles, slot.name, problem.as_deref());
            match slot.last {
                Some(last) if slot.fresh_at.elapsed() <= self.stale => out.merge(&last),
                Some(last) => out.merge(&last.unknown_like()),
                None if slot.fresh_at.elapsed() > self.stale => out.merge(&slot.unknown),
                None => {} // not answered yet: leave the section out for now
            }
        }
        out
    }
}

fn unknown_for(caps: &[&str]) -> Stats {
    let has = |c: &str| caps.contains(&c);
    Stats {
        cpu: has("stats.cpu").then(Cpu::default),
        ram: has("stats.ram").then(Ram::default),
        gpu: has("stats.gpu").then(Gpu::default),
        disk: has("stats.disk").then(Disk::default),
        net: has("stats.net").then(Net::default),
    }
}

/// Logs a source going wrong (or recovering) once, not every second.
fn report(troubles: &mut Troubles, name: &'static str, problem: Option<&str>) {
    match troubles.report(name, problem) {
        Some((Level::Info, text)) => tracing::info!("{text}"),
        Some((_, text)) => tracing::warn!("{text}"),
        None => {}
    }
}

impl Feed for StatsFeed {
    fn name(&self) -> &'static str {
        "stats"
    }
    fn policy(&self) -> Policy {
        // The heartbeat: always sent, every second, on a steady rhythm (the board marks us
        // offline after 5 s).
        Policy {
            always: true,
            steady: true,
            ..Policy::new(Duration::from_secs(1))
        }
    }
    fn capabilities(&self) -> Vec<&'static str> {
        self.slots.iter().flat_map(|s| s.caps.clone()).collect()
    }
    fn read(&mut self) -> Result<Option<Payload>, String> {
        Ok(Some(self.read_stats().to_data()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn rounds_like_python() {
        // Python: round(0.25, 1) == 0.2 (tie to even), round(0.35, 1) == 0.3 (0.35 is below the tie),
        // round(2.675, 2)-style cases follow the exact binary value.
        assert_eq!(round1(0.25), 0.2);
        assert_eq!(round1(0.35), 0.3);
        assert_eq!(round1(0.15), 0.1);
        assert_eq!(round1(0.75), 0.8);
        assert_eq!(round1(953.84), 953.8);
        assert!(round1(f64::NAN).is_nan());
    }

    #[test]
    fn cpu_load_from_time_deltas() {
        // (idle, kernel incl. idle, user)
        assert_eq!(cpu_load((100, 200, 100), (175, 300, 200)), Some(62.5)); // busy 125 of 200
        assert_eq!(cpu_load((100, 200, 100), (100, 200, 100)), None); // no time passed
        assert_eq!(cpu_load((100, 200, 100), (300, 300, 100)), Some(0.0)); // idle can't exceed total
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
    fn ram_in_megabytes() {
        let r = ram_mb(32 * 1024 * 1024 * 1024, 18 * 1024 * 1024 * 1024);
        assert_eq!((r.used_mb, r.total_mb), (Some(14 * 1024), Some(32 * 1024)));
        // Floor, not round: 1.5 MB used is 1 MB.
        assert_eq!(ram_mb(4 << 20, (4 << 20) - (3 << 19)).used_mb, Some(1));
    }

    #[test]
    fn disk_in_gigabytes_as_psutil() {
        let gib = 1u64 << 30;
        let d = disk_gb(954 * gib, 541 * gib);
        assert_eq!((d.used_gb, d.total_gb), (Some(413.0), Some(954.0)));
        // 1.25 GiB is an exact tie: Python's round gives 1.2.
        assert_eq!(disk_gb(gib + gib / 4, 0).used_gb, Some(1.2));
        // More free than total (a quota, a race): used is 0, never negative.
        assert_eq!(disk_gb(gib, 2 * gib).used_gb, Some(0.0));
    }

    #[test]
    fn temperatures_that_mean_no_sensor_are_unknown() {
        assert_eq!(plausible_temp(62.34), Some(62.3));
        for bad in [0.0, -273.0, 255.0, 0.5, f64::NAN, f64::INFINITY] {
            assert_eq!(plausible_temp(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_system_drive_root() {
        assert_eq!(drive_root(r"C:\Windows"), Some(r"C:\".into()));
        assert_eq!(drive_root(r"d:\x"), Some(r"d:\".into()));
        assert_eq!(drive_root(r"\\server\share"), None);
        assert_eq!(drive_root(""), None);
    }

    #[test]
    fn unknown_values_are_null_and_missing_sections_are_left_out() {
        let s = Stats {
            cpu: Some(Cpu { load: None }),
            gpu: Some(Gpu::default()),
            net: Some(Net::default()),
            ..Stats::default()
        };
        assert_eq!(
            Value::Object(s.to_data()),
            json!({
                "cpu": {"load": null, "temp": null},
                "gpu": {"load": null, "vram_used_mb": null, "vram_total_mb": null, "temp": null},
                "net": {"up_kbps": null, "down_kbps": null},
            })
        );
    }

    /// The ranges the mock board and PROTOCOL.md hold a known value to.
    fn in_range(section: &Value, key: &str, low: f64, high: Option<f64>) {
        match section.get(key) {
            None | Some(Value::Null) => {}
            Some(v) => {
                let n = v
                    .as_f64()
                    .unwrap_or_else(|| panic!("{key} is not a number: {v}"));
                assert!(
                    n.is_finite() && n >= low && high.is_none_or(|h| n <= h),
                    "{key} = {n}"
                );
            }
        }
    }

    /// Checks a `stats` payload against PROTOCOL.md (the same table as mock_board.py).
    pub(crate) fn assert_valid(data: &Map<String, Value>) {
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
            if let Some(section) = data.get(name) {
                for &(key, low, high) in fields {
                    in_range(section, key, low, high);
                }
            }
        }
    }

    #[test]
    fn a_full_payload_has_every_value_in_protocol_range() {
        let s = Stats {
            cpu: Some(Cpu { load: Some(23.4) }),
            ram: Some(ram_mb(32 << 30, 18 << 30)),
            gpu: Some(Gpu {
                load: Some(61.0),
                vram_used_mb: Some(3100),
                vram_total_mb: Some(8192),
                temp: plausible_temp(62.0),
            }),
            disk: Some(disk_gb(954 << 30, 541 << 30)),
            net: Some(Net {
                up_kbps: Some(120.4),
                down_kbps: Some(2311.9),
            }),
        };
        let data = s.to_data();
        assert_eq!(data.len(), 5);
        assert_valid(&data);
        assert_valid(&s.unknown_like().to_data());
    }

    // ---- the feed ----------------------------------------------------------------------

    struct Fake {
        name: &'static str,
        cap: &'static str,
        step: Box<dyn FnMut() -> Result<Stats, String> + Send>,
    }
    impl Fake {
        fn boxed(
            name: &'static str,
            cap: &'static str,
            step: impl FnMut() -> Result<Stats, String> + Send + 'static,
        ) -> Box<dyn StatsSource> {
            Box::new(Fake {
                name,
                cap,
                step: Box::new(step),
            })
        }
    }
    impl StatsSource for Fake {
        fn name(&self) -> &'static str {
            self.name
        }
        fn capabilities(&self) -> Vec<&'static str> {
            vec![self.cap]
        }
        fn read(&mut self) -> Result<Stats, String> {
            (self.step)()
        }
    }

    fn cpu(load: f64) -> Stats {
        Stats {
            cpu: Some(Cpu { load: Some(load) }),
            ..Stats::default()
        }
    }
    fn ram(mb: u64) -> Stats {
        Stats {
            ram: Some(Ram {
                used_mb: Some(mb),
                total_mb: Some(mb * 2),
            }),
            ..Stats::default()
        }
    }

    #[test]
    fn the_feed_merges_sources_and_advertises_what_they_have() {
        let mut f = StatsFeed::new(vec![
            Fake::boxed("stats (cpu)", "stats.cpu", || Ok(cpu(10.0))),
            Fake::boxed("stats (ram)", "stats.ram", || Ok(ram(5))),
        ]);
        assert_eq!(f.capabilities(), ["stats.cpu", "stats.ram"]);
        let m = Feed::read(&mut f).unwrap().unwrap();
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn a_source_without_capabilities_is_not_read_or_advertised() {
        struct Nothing;
        impl StatsSource for Nothing {
            fn name(&self) -> &'static str {
                "stats (nothing)"
            }
            fn capabilities(&self) -> Vec<&'static str> {
                vec![]
            }
            fn read(&mut self) -> Result<Stats, String> {
                panic!("must not be read")
            }
        }
        let mut f = StatsFeed::new(vec![Box::new(Nothing)]);
        assert!(f.capabilities().is_empty());
        assert!(Feed::read(&mut f).unwrap().unwrap().is_empty());
    }

    #[test]
    fn a_failing_source_is_unknown_at_once_and_the_others_carry_on() {
        let mut f = StatsFeed::new(vec![
            Fake::boxed("stats (cpu)", "stats.cpu", || Ok(cpu(10.0))),
            Fake::boxed("stats (ram)", "stats.ram", || Err("denied".into())),
        ]);
        let s = f.read_stats();
        assert_eq!(s.cpu, Some(Cpu { load: Some(10.0) }));
        assert_eq!(s.ram, Some(Ram::default())); // null values, never 0
    }

    #[test]
    fn a_stuck_source_never_stalls_the_heartbeat_and_goes_null_after_the_stale_time() {
        let release = Arc::new(AtomicBool::new(false));
        let gate = release.clone();
        let mut calls = 0;
        let mut f = StatsFeed::with_limits(
            vec![
                Fake::boxed("stats (cpu)", "stats.cpu", || Ok(cpu(10.0))),
                Fake::boxed("stats (ram)", "stats.ram", move || {
                    calls += 1;
                    if calls > 1 {
                        while !gate.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                    Ok(ram(5))
                }),
            ],
            Duration::from_millis(100),
            Duration::from_millis(450),
        );
        // A good first round.
        assert_eq!(f.read_stats().ram, Some(ram(5).ram.unwrap()));
        // The second read hangs: the round still ends on time, with the last good numbers.
        let t = Instant::now();
        let s = f.read_stats();
        assert!(
            t.elapsed() < Duration::from_millis(400),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(s.ram, Some(ram(5).ram.unwrap()));
        assert_eq!(s.cpu, Some(Cpu { load: Some(10.0) }));
        // Silent past the stale time: unknown, not the old numbers. The cpu is untouched.
        std::thread::sleep(Duration::from_millis(500));
        let s = f.read_stats();
        assert_eq!(s.ram, Some(Ram::default()));
        assert_eq!(s.cpu, Some(Cpu { load: Some(10.0) }));
        // It comes back: fresh numbers again.
        release.store(true, Ordering::SeqCst);
        let mut back = None;
        for _ in 0..50 {
            let s = f.read_stats();
            if s.ram == ram(5).ram {
                back = Some(s);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(back.is_some(), "the source never recovered");
    }

    #[test]
    fn a_source_that_never_answers_is_left_out_then_unknown() {
        let mut f = StatsFeed::with_limits(
            vec![Fake::boxed("stats (ram)", "stats.ram", || {
                std::thread::sleep(Duration::from_secs(5));
                Ok(ram(1))
            })],
            Duration::from_millis(50),
            Duration::from_millis(200),
        );
        assert_eq!(f.read_stats(), Stats::default());
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(f.read_stats().ram, Some(Ram::default()));
    }
}
