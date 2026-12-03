//! Stats through the Windows API.

mod d3dkmt;
mod disk;
mod gpu;
mod net;
pub mod pdh;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

use crate::{Cpu, Stats, StatsSource, cpu_load, processor_utility, ram_mb};
use pdh::{Counter, Query};

fn ticks(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

/// CPU load as Task Manager shows it (PDH `% Processor Utility`, which counts the clock speed),
/// and from `GetSystemTimes` when the counter has nothing (the first read, or no counter).
pub struct CpuSource {
    prev: Option<(u64, u64, u64)>,
    utility: Option<(Query, Counter)>,
}

impl CpuSource {
    pub fn new() -> Self {
        let utility = (|| {
            let mut query = Query::open().ok()?;
            let counter = query
                .add(r"\Processor Information(*)\% Processor Utility")
                .ok()?;
            let _ = query.collect(); // a rate needs a first sample
            Some((query, counter))
        })();
        Self {
            prev: Self::times(), // primed, so the first read already has a load
            utility,
        }
    }

    fn times() -> Option<(u64, u64, u64)> {
        let (mut idle, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: three valid out-pointers to FILETIMEs on our stack.
        unsafe {
            GetSystemTimes(
                Some(&mut idle as *mut _),
                Some(&mut kernel as *mut _),
                Some(&mut user as *mut _),
            )
        }
        .ok()?;
        Some((ticks(idle), ticks(kernel), ticks(user)))
    }
}

impl Default for CpuSource {
    fn default() -> Self {
        Self::new()
    }
}

impl StatsSource for CpuSource {
    fn name(&self) -> &'static str {
        "stats (cpu)"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.cpu"]
    }

    fn read(&mut self) -> Result<Stats, String> {
        let now = Self::times();
        let from_times = match (self.prev, now) {
            (Some(p), Some(n)) => cpu_load(p, n),
            _ => None,
        };
        self.prev = now;
        let from_counter = self.utility.as_mut().and_then(|(query, counter)| {
            query.collect().ok()?;
            processor_utility(&query.values(*counter).ok()?)
        });
        Ok(Stats {
            cpu: Some(Cpu {
                load: from_counter.or(from_times), // else unknown, not 0
            }),
            ..Stats::default()
        })
    }
}

pub struct RamSource;

impl StatsSource for RamSource {
    fn name(&self) -> &'static str {
        "stats (ram)"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.ram"]
    }
    fn read(&mut self) -> Result<Stats, String> {
        let mut mem = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `mem` is a valid MEMORYSTATUSEX with dwLength set, as the API requires.
        unsafe { GlobalMemoryStatusEx(&mut mem) }.map_err(|e| e.to_string())?;
        Ok(Stats {
            ram: Some(ram_mb(mem.ullTotalPhys, mem.ullAvailPhys)),
            ..Stats::default()
        })
    }
}

/// Everything this PC can report: CPU and RAM always, the rest only if its API answers here.
pub fn sources() -> Vec<Box<dyn StatsSource>> {
    let mut list: Vec<Box<dyn StatsSource>> = vec![Box::new(CpuSource::new()), Box::new(RamSource)];
    if let Some(s) = disk::DiskSource::new() {
        list.push(Box::new(s));
    }
    if let Some(s) = net::NetSource::new() {
        list.push(Box::new(s));
    }
    if let Some(s) = gpu::GpuSource::new() {
        list.push(Box::new(s));
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cpu_and_ram() {
        let mut cpu = CpuSource::new();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let load = cpu.read().unwrap().cpu.unwrap().load.expect("a load");
        assert!((0.0..=100.0).contains(&load));
        std::thread::sleep(std::time::Duration::from_millis(300));
        let load = cpu.read().unwrap().cpu.unwrap().load.expect("a load");
        eprintln!("cpu: {load} %");
        assert!((0.0..=100.0).contains(&load));
        let ram = RamSource.read().unwrap().ram.unwrap();
        let (used, total) = (ram.used_mb.unwrap(), ram.total_mb.unwrap());
        assert!(total > 512 && used <= total);
    }

    #[test]
    fn the_sources_advertise_what_they_have() {
        let caps: Vec<_> = sources().iter().flat_map(|s| s.capabilities()).collect();
        eprintln!("capabilities: {caps:?}");
        assert!(caps.contains(&"stats.cpu") && caps.contains(&"stats.ram"));
        assert!(caps.contains(&"stats.disk"));
    }

    #[test]
    fn every_source_gives_a_valid_payload_on_this_pc() {
        let mut feed = crate::StatsFeed::new(sources());
        let _ = feed.read_stats();
        std::thread::sleep(std::time::Duration::from_millis(1000));
        let data = feed.read_stats().to_data();
        eprintln!("{}", serde_json::Value::Object(data.clone()));
        crate::tests::assert_valid(&data);
        assert!(data.contains_key("cpu") && data.contains_key("ram") && data.contains_key("disk"));
    }
}
