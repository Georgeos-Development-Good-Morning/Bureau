//! What this process costs, for the Status page ("This app is using 0.3 % CPU, 9 MB"): its own
//! CPU time and working set, read from Windows. Only the tray process: the settings window's
//! WebView2 helpers are separate processes and are not counted (they exist only while the window
//! is open).

use std::time::{Duration, Instant};

use bureau_core::status::UsageView;

/// CPU share of the whole computer between two readings of a process's CPU time.
pub struct CpuMeter {
    cores: f64,
    last: Option<(Instant, u64)>,
    value: Option<f64>,
}

/// Readings closer than this reuse the last value: a share over a few milliseconds is noise.
const MIN_WINDOW: Duration = Duration::from_millis(500);

impl CpuMeter {
    pub fn new(cores: usize) -> Self {
        Self {
            cores: cores.max(1) as f64,
            last: None,
            value: None,
        }
    }

    /// `cpu_100ns` is the process's total kernel + user time so far, in 100 ns units. None on
    /// the first reading (there is nothing to compare with yet).
    pub fn sample(&mut self, now: Instant, cpu_100ns: u64) -> Option<f64> {
        match self.last {
            None => self.last = Some((now, cpu_100ns)),
            Some((then, before)) => {
                let wall = now.saturating_duration_since(then);
                if wall >= MIN_WINDOW {
                    let wall_100ns = wall.as_secs_f64() * 1e7;
                    let used = cpu_100ns.saturating_sub(before) as f64;
                    self.value = Some((used / (wall_100ns * self.cores) * 100.0).clamp(0.0, 100.0));
                    self.last = Some((now, cpu_100ns));
                }
            }
        }
        self.value
    }
}

/// This process's CPU time (100 ns units) and working set (bytes); None if Windows won't say.
#[cfg(windows)]
pub fn read_process() -> Option<(u64, u64)> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: the pseudo-handle of this process, and locals that outlive the calls.
    unsafe {
        let me = GetCurrentProcess();
        GetProcessTimes(me, &mut created, &mut exited, &mut kernel, &mut user).ok()?;
        if !K32GetProcessMemoryInfo(me, &mut counters, counters.cb).as_bool() {
            return None;
        }
    }
    Some((ticks(kernel) + ticks(user), counters.WorkingSetSize as u64))
}

#[cfg(not(windows))]
pub fn read_process() -> Option<(u64, u64)> {
    None
}

/// The meter and the reading together: what `Controls::usage` returns.
pub struct Usage {
    meter: std::sync::Mutex<CpuMeter>,
}

impl Usage {
    pub fn new() -> Self {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        Self {
            meter: std::sync::Mutex::new(CpuMeter::new(cores)),
        }
    }

    pub fn view(&self) -> UsageView {
        let Some((cpu, memory)) = read_process() else {
            return UsageView::default();
        };
        let cpu_percent = self
            .meter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sample(Instant::now(), cpu);
        UsageView {
            cpu_percent,
            memory_bytes: Some(memory),
        }
    }
}

impl Default for Usage {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_share_is_cpu_time_over_wall_time_over_cores() {
        let mut m = CpuMeter::new(4);
        let t0 = Instant::now();
        assert_eq!(m.sample(t0, 0), None, "nothing to compare with yet");
        // 0.2 s of CPU in 2 s on 4 cores = 2.5 %
        let v = m.sample(t0 + Duration::from_secs(2), 2_000_000).unwrap();
        assert!((v - 2.5).abs() < 1e-6, "{v}");
    }

    #[test]
    fn readings_too_close_together_keep_the_last_value() {
        let mut m = CpuMeter::new(1);
        let t0 = Instant::now();
        m.sample(t0, 0);
        let v = m.sample(t0 + Duration::from_secs(1), 1_000_000).unwrap();
        assert!((v - 10.0).abs() < 1e-6);
        assert_eq!(
            m.sample(t0 + Duration::from_millis(1100), 9_000_000),
            Some(v)
        );
        let v2 = m.sample(t0 + Duration::from_secs(2), 2_000_000).unwrap();
        assert!(
            (v2 - 10.0).abs() < 1e-6,
            "the baseline stayed at the last window: {v2}"
        );
    }

    #[test]
    fn it_never_goes_below_zero_or_above_a_hundred() {
        let mut m = CpuMeter::new(1);
        let t0 = Instant::now();
        m.sample(t0, 5_000_000);
        assert_eq!(m.sample(t0 + Duration::from_secs(1), 0), Some(0.0));
        let mut m = CpuMeter::new(1);
        m.sample(t0, 0);
        assert_eq!(m.sample(t0 + Duration::from_secs(1), u64::MAX), Some(100.0));
    }
}
