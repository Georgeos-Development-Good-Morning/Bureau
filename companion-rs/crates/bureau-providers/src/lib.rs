//! What the companion reads from this computer, through the OS's own API.

use std::time::Duration;

use bureau_core::feed::Feed;
use bureau_core::protocol::Message;
use serde_json::{Map, Value, json};

#[cfg(windows)]
pub mod windows;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cpu {
    pub load: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ram {
    pub used_mb: u64,
    pub total_mb: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stats {
    pub cpu: Option<Cpu>,
    pub ram: Option<Ram>,
}

impl Stats {
    /// The `stats` payload: only the sections this computer has; unknown values as null.
    pub fn to_data(&self) -> Map<String, Value> {
        let mut data = Map::new();
        if let Some(cpu) = self.cpu {
            data.insert("cpu".into(), json!({"load": cpu.load, "temp": null}));
        }
        if let Some(ram) = self.ram {
            data.insert(
                "ram".into(),
                json!({"used_mb": ram.used_mb, "total_mb": ram.total_mb}),
            );
        }
        data
    }
}

pub trait StatsProvider: Send {
    fn capabilities(&self) -> Vec<&'static str>;
    fn read(&mut self) -> Stats;
}

/// Percent busy between two (idle, kernel, user) samples; kernel time includes idle time.
pub fn cpu_load(prev: (u64, u64, u64), now: (u64, u64, u64)) -> Option<f64> {
    let idle = now.0.saturating_sub(prev.0);
    let total = now.1.saturating_sub(prev.1) + now.2.saturating_sub(prev.2);
    if total == 0 {
        return None;
    }
    let busy = total.saturating_sub(idle) as f64 / total as f64 * 100.0;
    Some((busy.clamp(0.0, 100.0) * 10.0).round() / 10.0)
}

pub fn ram_mb(total_bytes: u64, available_bytes: u64) -> Ram {
    const MB: u64 = 1024 * 1024;
    Ram {
        used_mb: total_bytes.saturating_sub(available_bytes) / MB,
        total_mb: total_bytes / MB,
    }
}

/// This OS's stats provider (M0: Windows; elsewhere nothing yet, so nothing is advertised).
pub fn system_stats() -> Box<dyn StatsProvider> {
    #[cfg(windows)]
    {
        Box::new(windows::WindowsStats::default())
    }
    #[cfg(not(windows))]
    {
        struct NoStats;
        impl StatsProvider for NoStats {
            fn capabilities(&self) -> Vec<&'static str> {
                vec![]
            }
            fn read(&mut self) -> Stats {
                Stats::default()
            }
        }
        Box::new(NoStats)
    }
}

pub struct StatsFeed {
    provider: Box<dyn StatsProvider>,
}

impl StatsFeed {
    pub fn new(provider: Box<dyn StatsProvider>) -> Self {
        Self { provider }
    }
}

impl Feed for StatsFeed {
    fn name(&self) -> &'static str {
        "stats"
    }
    fn period(&self) -> Duration {
        Duration::from_secs(1) // also the heartbeat: the board marks us offline after 5 s
    }
    fn capabilities(&self) -> Vec<&'static str> {
        self.provider.capabilities()
    }
    fn next(&mut self) -> Result<Option<Message>, String> {
        Ok(Some(Message::new("stats", self.provider.read().to_data())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cpu_load_from_time_deltas() {
        // (idle, kernel incl. idle, user)
        assert_eq!(cpu_load((100, 200, 100), (175, 300, 200)), Some(62.5)); // busy 125 of 200
        assert_eq!(cpu_load((100, 200, 100), (100, 200, 100)), None); // no time passed
        assert_eq!(cpu_load((100, 200, 100), (300, 300, 100)), Some(0.0)); // idle can't exceed total
    }

    #[test]
    fn ram_in_megabytes() {
        let r = ram_mb(32 * 1024 * 1024 * 1024, 18 * 1024 * 1024 * 1024);
        assert_eq!((r.used_mb, r.total_mb), (14 * 1024, 32 * 1024));
    }

    #[test]
    fn unknown_load_is_null_and_missing_sections_are_left_out() {
        let s = Stats {
            cpu: Some(Cpu { load: None }),
            ram: None,
        };
        assert_eq!(
            serde_json::Value::Object(s.to_data()),
            json!({"cpu": {"load": null, "temp": null}})
        );
    }

    #[test]
    fn stats_feed_always_sends() {
        struct Nothing;
        impl StatsProvider for Nothing {
            fn capabilities(&self) -> Vec<&'static str> {
                vec![]
            }
            fn read(&mut self) -> Stats {
                Stats::default()
            }
        }
        let mut f = StatsFeed::new(Box::new(Nothing));
        let m = f.next().unwrap().unwrap();
        assert_eq!((m.kind.as_str(), m.data.len()), ("stats", 0));
    }
}
