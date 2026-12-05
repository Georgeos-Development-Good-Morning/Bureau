//! What the companion reads from this computer, through the OS's own API.

pub mod countdowns;
pub mod dispatch;
pub mod flash;
pub mod focus;
pub mod github;
pub mod govee;
pub mod govee_ble;
pub mod gpu_counters;
pub mod gtfs;
pub mod handler;
pub mod keys;
pub mod launch;
pub mod lenient;
pub mod lights;
pub mod localtime;
pub mod lyrics;
pub mod media;
pub mod net;
pub mod shortcut;
pub mod stats;
pub mod stm;
pub mod sysinfo;
pub mod transit;
pub mod uptime;
pub mod web;

pub use media::{MediaFeed, MediaProvider, MediaSent, MediaState, NowPlaying, SentMedia};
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

/// The stats sources that take long to open, probing already (M1: Windows' GPU). Added to the
/// capabilities by `StatsFeed::settle` when ready.
pub fn system_late_stats_sources() -> Option<LateSource> {
    #[cfg(windows)]
    {
        Some(windows::late_sources())
    }
    #[cfg(not(windows))]
    {
        None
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

/// Called once at the start of `bureau run`: nothing launched afterwards may be found through
/// the current folder (Windows: safe search mode, working folder = system folder).
pub fn harden_process() {
    #[cfg(windows)]
    windows::shortcuts::harden_process();
}

/// Asks the OS to run this process in its low-power mode (Windows: EcoQoS, "efficiency mode").
/// A refusal is logged once at debug; returns whether it was accepted. No-op elsewhere. Not used by
/// `bureau run`: it lowers power but raises CPU time several-fold (see `windows/power.rs`).
pub fn save_power() -> bool {
    #[cfg(windows)]
    {
        windows::power::save_power()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Opens a folder in the file manager (Windows: Explorer). The caller builds the path.
pub fn open_folder(dir: &std::path::Path) -> Result<(), bureau_core::actions::ActionError> {
    #[cfg(windows)]
    {
        harden_process();
        windows::shortcuts::open_folder(dir)
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        Err(bureau_core::actions::ActionError::new("not supported"))
    }
}

/// Opens an existing `.toml` file with the program the person uses for such files.
pub fn open_toml_file(file: &std::path::Path) -> Result<(), bureau_core::actions::ActionError> {
    #[cfg(windows)]
    {
        harden_process();
        windows::shortcuts::open_document(file)
    }
    #[cfg(not(windows))]
    {
        let _ = file;
        Err(bureau_core::actions::ActionError::new("not supported"))
    }
}

/// This OS's shortcut runner (M1: Windows).
pub fn system_shortcuts() -> Option<std::sync::Arc<dyn shortcut::ShortcutRunner>> {
    #[cfg(windows)]
    {
        // Idempotent (a `Once`): nothing is launched before the process is hardened, even if
        // the caller forgot `harden_process`.
        harden_process();
        Some(std::sync::Arc::new(windows::shortcuts::WindowsShortcuts))
    }
    #[cfg(not(windows))]
    {
        None
    }
}
