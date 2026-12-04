//! Which terminal window a session lives in (window_focus.py): is it in front, and bring it to the
//! front. The OS calls are in `windows/focus.rs`; what decides which window, and which processes
//! a hook records, is here and tested on every OS.
//!
//! A session's terminal is found from the process ids its hook recorded (the hook's parents up to
//! the desktop shell). The window is a visible top-level window owned by one of them; with several
//! (a terminal with many windows is one process) the topmost wins, so a terminal with several
//! windows may raise the wrong one. The ids come from a file the companion distrusts, so they only
//! ever select among existing windows; nothing here runs a program.

use std::collections::HashMap;
use std::sync::Arc;

use bureau_core::claude::{Chain, PIDS_MAX};
use bureau_core::claude_tracker::Focus;

/// Where the walk up the parents stops: above these is the desktop, not a terminal.
pub const DESKTOP_EXES: [&str; 9] = [
    "explorer.exe",
    "winlogon.exe",
    "services.exe",
    "wininit.exe",
    "userinit.exe",
    "svchost.exe",
    "csrss.exe",
    "smss.exe",
    "system",
];

/// The parents of `own` in a process table (`pid -> (parent pid, lower-case exe name)`), nearest
/// first, up to (not including) the desktop shell. The walk also stops at a process missing from
/// the table, at a loop, and after `limit` ids.
pub fn chain_from_table(table: &HashMap<u32, (u32, String)>, own: u32, limit: usize) -> Vec<u32> {
    let mut chain = Vec::new();
    let mut pid = table.get(&own).map_or(0, |e| e.0);
    while pid != 0 && chain.len() < limit && !chain.contains(&pid) {
        let Some((parent, exe)) = table.get(&pid) else {
            break;
        };
        if DESKTOP_EXES.contains(&exe.as_str()) {
            break;
        }
        chain.push(pid);
        pid = *parent;
    }
    chain
}

/// The window to raise: among `windows` (`(handle, pid)`, top first), one owned by a process in
/// `pids`; the pid nearest the end of the chain (the terminal, not the shell) is preferred.
pub fn find_window<T: Copy>(pids: &[u32], windows: &[(T, u32)]) -> Option<T> {
    pids.iter()
        .rev()
        .find_map(|pid| windows.iter().find(|(_, owner)| owner == pid).map(|w| w.0))
}

/// The real window support on Windows, none elsewhere (no "Show" button, nothing cleared by
/// looking at a terminal).
pub fn system_focus() -> Arc<dyn Focus> {
    #[cfg(windows)]
    {
        Arc::new(crate::windows::focus::WindowFocus)
    }
    #[cfg(not(windows))]
    {
        Arc::new(bureau_core::claude_tracker::NoFocus)
    }
}

/// What a hook records about its parents: their ids and, on Windows, when each was created, so
/// an id reused by another process later is not mistaken for the terminal. Empty elsewhere.
pub fn hook_chain() -> Chain {
    #[cfg(windows)]
    {
        use crate::windows::focus::{process_chain, process_creation_time};
        let pids = process_chain(PIDS_MAX);
        let times =
            bureau_core::claude::verified_times(std::process::id(), &pids, process_creation_time);
        Chain {
            pids,
            times: Some(times),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = PIDS_MAX;
        Chain::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[(u32, u32, &str)]) -> HashMap<u32, (u32, String)> {
        rows.iter()
            .map(|(p, parent, exe)| (*p, (*parent, exe.to_string())))
            .collect()
    }

    #[test]
    fn the_terminal_window_is_the_outermost_process_with_one() {
        let windows = [(1u32, 20), (2, 30), (3, 10)];
        assert_eq!(find_window(&[10, 20, 30], &windows), Some(2));
        assert_eq!(find_window(&[10, 20], &windows), Some(1));
        assert_eq!(find_window(&[10], &windows), Some(3));
        assert_eq!(find_window(&[99], &windows), None);
        assert_eq!(find_window(&[], &windows), None);
        assert_eq!(find_window::<u32>(&[10], &[]), None);
    }

    #[test]
    fn the_walk_up_stops_at_the_desktop() {
        // hook(100) <- bash(90) <- WindowsTerminal(80) <- explorer(70) <- userinit(60)
        let t = table(&[
            (100, 90, "bureau-cli.exe"),
            (90, 80, "bash.exe"),
            (80, 70, "windowsterminal.exe"),
            (70, 60, "explorer.exe"),
            (60, 0, "userinit.exe"),
        ]);
        assert_eq!(chain_from_table(&t, 100, 12), [90, 80]);
        assert_eq!(chain_from_table(&t, 100, 1), [90]);
        assert!(chain_from_table(&t, 999, 12).is_empty(), "not in the table");
    }

    #[test]
    fn the_walk_survives_loops_and_gaps() {
        let looped = table(&[(1, 2, "a.exe"), (2, 3, "b.exe"), (3, 2, "c.exe")]);
        assert_eq!(chain_from_table(&looped, 1, 12), [2, 3]);
        let gap = table(&[(1, 5, "a.exe")]);
        assert!(
            chain_from_table(&gap, 1, 12).is_empty(),
            "the parent has exited"
        );
        let orphan = table(&[(1, 0, "a.exe")]);
        assert!(chain_from_table(&orphan, 1, 12).is_empty());
    }

    #[test]
    fn off_windows_nothing_can_be_shown() {
        if !cfg!(windows) {
            let f = system_focus();
            assert!(!f.available());
            assert_eq!(f.foreground_pid(), None);
            assert!(hook_chain().pids.is_empty());
        }
    }
}
