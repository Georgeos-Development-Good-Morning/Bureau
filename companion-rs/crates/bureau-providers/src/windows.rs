//! Stats through the Windows API.

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

use crate::{Cpu, Stats, StatsProvider, cpu_load, ram_mb};

fn ticks(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

#[derive(Default)]
pub struct WindowsStats {
    prev: Option<(u64, u64, u64)>,
}

impl WindowsStats {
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

impl StatsProvider for WindowsStats {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.cpu", "stats.ram"]
    }

    fn read(&mut self) -> Stats {
        let now = Self::times();
        let load = match (self.prev, now) {
            (Some(p), Some(n)) => cpu_load(p, n),
            _ => None, // the first reading has nothing to compare with: unknown, not 0
        };
        self.prev = now;
        let mut mem = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `mem` is a valid MEMORYSTATUSEX with dwLength set, as the API requires.
        let ram = unsafe { GlobalMemoryStatusEx(&mut mem) }
            .ok()
            .map(|_| ram_mb(mem.ullTotalPhys, mem.ullAvailPhys));
        Stats {
            cpu: Some(Cpu { load }),
            ram,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_computer() {
        let mut s = WindowsStats::default();
        let first = s.read();
        assert_eq!(first.cpu.unwrap().load, None);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let second = s.read();
        let load = second.cpu.unwrap().load.expect("a load after two samples");
        assert!((0.0..=100.0).contains(&load));
        let ram = second.ram.expect("memory status");
        assert!(ram.total_mb > 512 && ram.used_mb <= ram.total_mb);
    }
}
