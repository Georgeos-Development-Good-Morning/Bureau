//! What the companion reads from this computer, through the OS's own API.

pub mod dispatch;
pub mod gpu_counters;
pub mod handler;
pub mod keys;
pub mod media;
pub mod net;
pub mod shortcut;
pub mod stats;

pub use media::{MediaFeed, MediaProvider, MediaState, NowPlaying};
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

/// This OS's media provider, if it has one (M1: Windows).
pub fn system_media() -> Option<std::sync::Arc<dyn MediaProvider>> {
    #[cfg(windows)]
    {
        Some(std::sync::Arc::new(windows::media::WindowsMedia::new()))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// This OS's shortcut runner (M1: Windows).
pub fn system_shortcuts() -> Option<std::sync::Arc<dyn shortcut::ShortcutRunner>> {
    #[cfg(windows)]
    {
        Some(std::sync::Arc::new(windows::shortcuts::WindowsShortcuts))
    }
    #[cfg(not(windows))]
    {
        None
    }
}
