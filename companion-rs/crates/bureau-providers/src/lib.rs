//! What the companion reads from this computer, through the OS's own API.

pub mod gpu_counters;
pub mod net;
pub mod stats;

pub use stats::*;

#[cfg(windows)]
pub mod windows;

/// This OS's stats sources (M1: Windows; elsewhere none yet, so nothing is advertised).
pub fn system_stats_sources() -> Vec<StatsSource> {
    #[cfg(windows)]
    {
        windows::sources()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}
