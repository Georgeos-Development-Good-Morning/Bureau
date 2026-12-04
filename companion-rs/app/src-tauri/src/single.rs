//! One tray app per config folder: a named mutex. `companion.lock` (bureau-core's `lock.rs`)
//! is the other half: it stops the tray app and the command line (or the Python app) from
//! running side by side, and `lifecycle.rs` checks it. The mutex is what a second launch of the
//! tray app itself meets first, before a tray icon or a window exists.

use std::io;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::PCWSTR;

/// Held for the life of the process; the OS releases the mutex when it closes.
pub struct Guard(HANDLE);

// SAFETY: a mutex handle is only ever closed, from whichever thread drops the guard.
unsafe impl Send for Guard {}
unsafe impl Sync for Guard {}

impl Drop for Guard {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateMutexW and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The mutex name for a config folder: the same folder, the same name, so two tray apps with
/// the same config exclude each other and two with different `BUREAU_CONFIG_DIR`s (tests,
/// measurements) don't. `Local\` is per sign-in session.
pub fn mutex_name(dir: &Path) -> String {
    let text = dir.to_string_lossy().to_lowercase().replace('/', "\\");
    // FNV-1a: a stable name, no dependency.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.trim_end_matches('\\').bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("Local\\BureauCompanionTray-{hash:016x}")
}

/// Some(guard) when this process now owns the name; None when another process already does.
pub fn acquire(name: &str) -> io::Result<Option<Guard>> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }
        .map_err(|e| io::Error::other(e.to_string()))?;
    // Read right after the call: it is the call's own answer (success, but the name existed).
    // SAFETY: plain query of this thread's last error.
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let guard = Guard(handle);
    Ok((!existed).then_some(guard)) // dropping `guard` closes our handle to the existing mutex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_holder_at_a_time() {
        let name = format!("Local\\BureauTest-single-{}", std::process::id());
        let first = acquire(&name).unwrap().expect("free at first");
        assert!(
            acquire(&name).unwrap().is_none(),
            "a second must be refused"
        );
        assert!(acquire(&name).unwrap().is_none(), "and a third");
        drop(first);
        assert!(
            acquire(&name).unwrap().is_some(),
            "free again once released"
        );
    }

    #[test]
    fn the_name_follows_the_folder_not_its_spelling() {
        let a = mutex_name(Path::new(r"C:\Users\Me\AppData\Roaming\bureau"));
        assert_eq!(
            a,
            mutex_name(Path::new(r"c:/users/me/appdata/roaming/bureau/"))
        );
        assert_ne!(a, mutex_name(Path::new(r"C:\temp\bureau-measure")));
        assert!(a.starts_with("Local\\BureauCompanionTray-"));
    }
}
