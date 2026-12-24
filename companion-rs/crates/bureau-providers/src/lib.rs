//! What the companion reads from this computer, through the OS's own API.

pub mod countdowns;
pub mod dispatch;
pub mod display;
pub mod flash;
pub mod focus;
pub mod github;
pub mod govee;
pub mod govee_ble;
pub mod govee_cloud;
pub mod gpu_counters;
pub mod gtfs;
pub mod handler;
pub mod integration;
pub mod internet;
pub mod keys;
pub mod lane;
pub mod launch;
pub mod lenient;
pub mod light_reading;
pub mod light_state;
pub mod lights;
pub mod localtime;
pub mod lyrics;
pub mod media;
pub mod mic;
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

/// How long `govee-scan --ble` listens.
pub const BLE_SCAN_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Govee lights advertising nearby, strongest first (Windows; elsewhere an explanation).
pub fn scan_ble_lights(wait: std::time::Duration) -> Result<Vec<govee_ble::BleLight>, String> {
    #[cfg(windows)]
    {
        windows::ble::scan_adverts(wait)
            .map(|heard| govee_ble::lights_heard(&heard))
            .map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = wait;
        Err("Bluetooth scanning is Windows-only for now".into())
    }
}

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

/// This OS's word on whether its monitor is on (M1: Windows).
pub fn system_display() -> Option<std::sync::Arc<dyn display::Display>> {
    #[cfg(windows)]
    {
        Some(std::sync::Arc::new(windows::display::WindowsDisplay))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// This OS's default microphones (M1: Windows).
pub fn system_mics() -> Option<std::sync::Arc<dyn mic::Microphones>> {
    #[cfg(windows)]
    {
        Some(std::sync::Arc::new(windows::volume::WindowsMics))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// This OS's network byte counters (M1: Windows).
pub fn system_counters() -> Option<std::sync::Arc<dyn net::ByteCounters>> {
    #[cfg(windows)]
    {
        Some(std::sync::Arc::new(windows::net::WindowsCounters))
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

/// What opens a web page in the person's browser on this OS (M1: Windows).
pub fn system_url_opener() -> Option<std::sync::Arc<dyn shortcut::UrlOpener>> {
    #[cfg(windows)]
    {
        harden_process();
        Some(std::sync::Arc::new(windows::shortcuts::WindowsShortcuts))
    }
    #[cfg(not(windows))]
    {
        None
    }
}
