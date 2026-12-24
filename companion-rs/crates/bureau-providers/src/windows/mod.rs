//! Stats through the Windows API.

pub(crate) mod ble;
mod d3dkmt;
mod disk;
pub mod display;
pub mod focus;
mod gpu;
pub mod media;
pub(crate) mod net;
pub mod pdh;
pub mod power;
pub mod shortcuts;
pub mod sysinfo;
pub(crate) mod volume;

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Foundation::{AsyncStatus, IAsyncInfo, IAsyncOperation};
use windows::Win32::Foundation::{E_ABORT, ERROR_TIMEOUT, FILETIME, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::Interface;

use crate::{
    Cpu, LateSource, Stats, StatsSource, TryProvider, cpu_load, from_try, processor_utility, ram_mb,
};
use pdh::{Counter, Query};

/// Every thread that calls WinRT joins the multithreaded apartment once, and the process keeps
/// an MTA alive (`CoIncrementMTAUsage`, once) so a thread that was put in a single-threaded
/// apartment by someone else can still call WinRT.
pub(crate) fn ensure_apartment() {
    static MTA: OnceLock<()> = OnceLock::new();
    thread_local! { static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    DONE.with(|d| {
        if !d.get() {
            // SAFETY: plain apartment init; "already initialised" results are fine.
            if let Err(e) = unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
                if e.code() == RPC_E_CHANGED_MODE {
                    tracing::debug!("this thread is already in a single-threaded apartment");
                } else {
                    tracing::debug!("RoInitialize: {e}");
                }
            }
            d.set(true);
        }
    });
    MTA.get_or_init(|| {
        // SAFETY: no arguments; the cookie is kept for the life of the process, on purpose.
        if let Err(e) = unsafe { CoIncrementMTAUsage() } {
            tracing::debug!("CoIncrementMTAUsage: {e}");
        }
    });
}

/// Waits for a WinRT operation until `deadline` and cancels it if it isn't done by then
/// (`ERROR_TIMEOUT`): `join()` has no limit, and an app that stops answering would hold its thread
/// for ever. A null result (Windows' "found nothing") is an error with a success code; a
/// cancelled operation is `E_ABORT`.
pub(crate) fn wait_until<T: windows::core::RuntimeType + 'static>(
    op: &IAsyncOperation<T>,
    deadline: Instant,
) -> windows::core::Result<T> {
    let info: IAsyncInfo = op.cast()?;
    loop {
        match info.Status()? {
            AsyncStatus::Started => {}
            AsyncStatus::Completed => return op.GetResults(),
            AsyncStatus::Canceled => return Err(E_ABORT.into()),
            _ => return Err(info.ErrorCode()?.into()),
        }
        if Instant::now() >= deadline {
            let _ = info.Cancel();
            return Err(ERROR_TIMEOUT.to_hresult().into());
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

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
                .add(r"\Processor Information(_Total)\% Processor Utility")
                .ok()?;
            // One instance, not every core's: collecting it costs half as much, and nothing but
            // the total is read.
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

impl TryProvider for CpuSource {
    fn name(&self) -> &'static str {
        "cpu"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.cpu"]
    }

    fn try_read(&mut self) -> Result<Stats, String> {
        let now = Self::times();
        let from_times = match (self.prev, now) {
            (Some(p), Some(n)) => cpu_load(p, n),
            _ => None,
        };
        self.prev = now;
        let from_counter = self.utility.as_mut().and_then(|(query, counter)| {
            query.collect().ok()?;
            processor_utility(&[("_Total".to_string(), query.value(*counter).ok()?)])
        });
        Ok(Stats {
            cpu: Some(Cpu {
                load: from_counter.or(from_times), // else unknown, not 0
                temp: None,                        // no reliable user-mode CPU temperature (spec)
            }),
            ..Stats::default()
        })
    }
}

pub struct RamSource;

impl TryProvider for RamSource {
    fn name(&self) -> &'static str {
        "ram"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.ram"]
    }
    fn try_read(&mut self) -> Result<Stats, String> {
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
pub fn sources() -> Vec<StatsSource> {
    let mut list = vec![from_try(CpuSource::new()), from_try(RamSource)];
    if let Some(s) = disk::DiskSource::new() {
        list.push(from_try(s));
    }
    if let Some(s) = net::NetSource::new() {
        list.push(from_try(s));
    }
    list
}

/// The GPU, which is slow to open (its counters list every process's engines): probed on a thread
/// of its own, so that connecting does not wait behind it. See `StatsFeed::settle`.
pub fn late_sources() -> LateSource {
    LateSource::spawn(|| gpu::GpuSource::new().map(from_try))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bureau_core::feed::{Feed, Round};

    #[test]
    fn reads_cpu_and_ram() {
        let mut cpu = CpuSource::new();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let load = cpu.try_read().unwrap().cpu.unwrap().load.expect("a load");
        assert!((0.0..=100.0).contains(&load));
        std::thread::sleep(std::time::Duration::from_millis(300));
        let load = cpu.try_read().unwrap().cpu.unwrap().load.expect("a load");
        eprintln!("cpu: {load} %");
        assert!((0.0..=100.0).contains(&load));
        let ram = RamSource.try_read().unwrap().ram.unwrap();
        let (used, total) = (ram.used_mb.unwrap(), ram.total_mb.unwrap());
        assert!(total > 512 && used <= total);
    }

    #[test]
    fn the_sources_advertise_what_they_have() {
        let caps: Vec<_> = sources()
            .iter()
            .flat_map(|s| s.provider.capabilities())
            .collect();
        eprintln!("capabilities: {caps:?}");
        assert!(caps.contains(&"stats.cpu") && caps.contains(&"stats.ram"));
        assert!(caps.contains(&"stats.disk"));
    }

    #[test]
    fn every_source_gives_a_valid_payload_on_this_pc() {
        let mut feed = crate::StatsFeed::new(sources());
        let _ = feed.round(&Round::default());
        std::thread::sleep(std::time::Duration::from_millis(1000));
        let data = feed.round(&Round::default()).unwrap().message.unwrap();
        eprintln!("{}", serde_json::Value::Object(data.clone()));
        crate::stats::tests::assert_valid(&data);
        assert!(data.contains_key("cpu") && data.contains_key("ram") && data.contains_key("disk"));
    }
}
