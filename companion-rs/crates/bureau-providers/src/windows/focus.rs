//! Window focus through the Windows API: the foreground window, the windows
//! of some processes, and bringing one to the front. The deciding logic is in `crate::focus`.
//!
//! Process ids come from a file the companion distrusts (and ultimately from nothing the board
//! sends), and a creation time recorded by the hook must still match: they only ever select among
//! existing windows. Nothing here starts a program.

use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;

use bureau_core::actions::ActionError;
use bureau_core::claude_tracker::Focus;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, HWND, LPARAM, STILL_ACTIVE,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, GetExitCodeProcess,
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, EnumWindows, GW_OWNER, GWL_EXSTYLE,
    GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowThreadProcessId, IsHungAppWindow,
    IsIconic, IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindowAsync, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use crate::focus::{chain_from_table, find_window};

/// A window handle kept as a number, so it can sit in a list that crosses threads.
type Handle = isize;

fn hwnd(h: Handle) -> HWND {
    HWND(h as *mut c_void)
}

fn window_pid(h: Handle) -> Option<u32> {
    let mut pid = 0u32;
    // SAFETY: a plain query with a valid out-pointer; a stale handle just gives 0.
    unsafe { GetWindowThreadProcessId(hwnd(h), Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// (handle, owner pid) of the foreground window; None when there is none.
fn foreground() -> Option<(Handle, u32)> {
    // SAFETY: no arguments.
    let h = unsafe { GetForegroundWindow() };
    if h.0.is_null() {
        return None;
    }
    let h = h.0 as Handle;
    Some((h, window_pid(h)?))
}

/// The process that owns the window in front, or None (nothing in front).
pub fn foreground_pid() -> Option<u32> {
    foreground().map(|f| f.1)
}

/// When a process was created (a FILETIME as a number), or None if it can't be asked (gone, or
/// not ours to look at).
pub fn process_creation_time(pid: u32) -> Option<u64> {
    // SAFETY: the handle is closed below; the four FILETIMEs are on our stack.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut created, mut exited, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        let got = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user);
        let _ = CloseHandle(handle);
        got.ok()?;
        Some((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
    }
}

/// Has the process that had this id and creation time certainly ended? Not when Windows won't
/// say (a process we may not ask about).
pub fn process_ended(pid: u32, created: u64) -> bool {
    // SAFETY: the handle is closed below; the exit code is on our stack.
    unsafe {
        let handle = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => h,
            // What Windows answers for an id no process has.
            Err(e) => return e.code() == ERROR_INVALID_PARAMETER.to_hresult(),
        };
        // A process that has ended stays there while anyone holds a handle to it.
        let mut code = 0u32;
        let exited = GetExitCodeProcess(handle, &mut code).is_ok() && code != STILL_ACTIVE.0 as u32;
        let _ = CloseHandle(handle);
        exited || process_creation_time(pid).is_some_and(|now| now != created)
    }
}

/// Is `pid` still the process the hook saw (same creation time)?
pub fn matches_process(pid: u32, times: &BTreeMap<String, u64>) -> bool {
    times
        .get(&pid.to_string())
        .is_some_and(|expected| process_creation_time(pid) == Some(*expected))
}

/// Process ids of this process's parents, nearest first, up to (not including) the desktop
/// shell; empty on any failure. "Show on PC" looks for the session's terminal window among them.
pub fn process_chain(limit: usize) -> Vec<u32> {
    let mut table: HashMap<u32, (u32, String)> = HashMap::new();
    // SAFETY: a snapshot handle closed below, and a correctly sized entry.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snap, &mut entry).is_ok();
        while more {
            let n = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            table.insert(
                entry.th32ProcessID,
                (
                    entry.th32ParentProcessID,
                    String::from_utf16_lossy(&entry.szExeFile[..n]).to_lowercase(),
                ),
            );
            more = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    chain_from_table(&table, std::process::id(), limit)
}

/// (handle, owner pid) of the visible, un-owned windows that are not tool windows, top first.
pub fn top_level_windows() -> Vec<(Handle, u32)> {
    unsafe extern "system" fn visit(h: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the pointer to the Vec below, alive for the whole EnumWindows call.
        let found = unsafe { &mut *(found.0 as *mut Vec<(Handle, u32)>) };
        // SAFETY: plain queries about `h`, which EnumWindows just gave us.
        let (visible, owned, style) = unsafe {
            (
                IsWindowVisible(h).as_bool(),
                GetWindow(h, GW_OWNER).is_ok_and(|o| !o.0.is_null()),
                GetWindowLongW(h, GWL_EXSTYLE) as u32,
            )
        };
        if visible
            && !owned
            && style & WS_EX_TOOLWINDOW.0 == 0
            && let Some(pid) = window_pid(h.0 as Handle)
        {
            found.push((h.0 as Handle, pid));
        }
        BOOL(1)
    }
    let mut found: Vec<(Handle, u32)> = Vec::new();
    // SAFETY: the callback only touches the Vec, which outlives this call.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut found as *mut _ as isize)) };
    found
}

/// Restores and brings `window` to the front. Windows lets only the foreground process do this,
/// so the companion first lets itself (`AllowSetForegroundWindow`) and joins the input queue of
/// whoever is in front (`AttachThreadInput`), then leaves it again. A window that does not answer
/// (its own or the one in front) is left alone: attaching to a hung thread's input queue would
/// hang this one too, and `ShowWindowAsync` never waits for the target.
fn raise_window(window: Handle) -> bool {
    let h = hwnd(window);
    // SAFETY: plain calls on a window handle and thread ids; the attach is undone below.
    unsafe {
        let front = GetForegroundWindow();
        if IsHungAppWindow(h).as_bool() || (!front.0.is_null() && IsHungAppWindow(front).as_bool())
        {
            return false;
        }
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        let _ = AllowSetForegroundWindow(GetCurrentProcessId());
        let mine = GetCurrentThreadId();
        let theirs = if front.0.is_null() {
            0
        } else {
            GetWindowThreadProcessId(front, None)
        };
        let attached =
            theirs != 0 && theirs != mine && AttachThreadInput(mine, theirs, true).as_bool();
        let _ = BringWindowToTop(h);
        let ok = SetForegroundWindow(h).as_bool();
        if attached {
            let _ = AttachThreadInput(mine, theirs, false);
        }
        ok && foreground().is_some_and(|f| f.0 == window)
    }
}

/// Brings the terminal window of a process chain to the front. "not supported" without ids,
/// "not found" when no such window exists (the terminal was closed, or the ids are no longer the
/// processes the hook saw), "permission denied" when Windows refused to raise it.
pub fn show(pids: &[u32], times: &BTreeMap<String, u64>) -> Result<(), ActionError> {
    if pids.is_empty() {
        return Err(ActionError::new("not supported"));
    }
    let verified: Vec<u32> = pids
        .iter()
        .copied()
        .filter(|p| matches_process(*p, times))
        .collect();
    let window = if verified.is_empty() {
        None
    } else {
        find_window(&verified, &top_level_windows())
    };
    // The owner is looked up again: a window may have changed hands since the list was made.
    let window = window.filter(|w| {
        window_pid(*w).is_some_and(|o| verified.contains(&o) && matches_process(o, times))
    });
    let Some(window) = window else {
        return Err(ActionError::new("not found"));
    };
    if raise_window(window) {
        Ok(())
    } else {
        Err(ActionError::new("permission denied"))
    }
}

/// The real window support (`Focus` for the tracker).
pub struct WindowFocus;

impl Focus for WindowFocus {
    fn available(&self) -> bool {
        true
    }

    fn foreground_pid(&self) -> Option<u32> {
        foreground_pid()
    }

    fn matches_process(&self, pid: u32, times: &BTreeMap<String, u64>) -> bool {
        matches_process(pid, times)
    }

    fn ended(&self, pid: u32, created: u64) -> bool {
        process_ended(pid, created)
    }

    fn show(&self, pids: &[u32], times: &BTreeMap<String, u64>) -> Result<(), ActionError> {
        show(pids, times)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SW_SHOWNOACTIVATE, ShowWindow, WS_EX_NOACTIVATE,
        WS_OVERLAPPED, WS_VISIBLE,
    };
    use windows::core::w;

    /// A small visible window of this process, far off screen and never activated (the built-in
    /// STATIC class needs no registration). Destroyed on drop.
    struct Helper(HWND);

    impl Helper {
        fn new() -> Self {
            // SAFETY: a plain window of a system class, created and destroyed on this thread.
            let h = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("STATIC"),
                    w!("bureau focus test"),
                    WS_OVERLAPPED | WS_VISIBLE,
                    -32000,
                    -32000,
                    10,
                    10,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .expect("create the helper window");
            // SAFETY: `h` was just made.
            let _ = unsafe { ShowWindow(h, SW_SHOWNOACTIVATE) };
            Self(h)
        }

        fn handle(&self) -> Handle {
            self.0.0 as Handle
        }
    }

    impl Drop for Helper {
        fn drop(&mut self) {
            // SAFETY: the window made in `new`, on its own thread.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    fn own_times() -> BTreeMap<String, u64> {
        let pid = std::process::id();
        BTreeMap::from([(pid.to_string(), process_creation_time(pid).unwrap())])
    }

    #[test]
    fn a_process_has_a_creation_time_and_a_changed_one_does_not_match() {
        let pid = std::process::id();
        let times = own_times();
        assert!(matches_process(pid, &times));
        let wrong = BTreeMap::from([(pid.to_string(), times[&pid.to_string()] + 1)]);
        assert!(!matches_process(pid, &wrong));
        assert!(
            !matches_process(pid, &BTreeMap::new()),
            "no recorded time: no match"
        );
        assert_eq!(process_creation_time(0xFFFF_FFF0), None);
        let created = process_creation_time(pid).unwrap();
        assert!(!process_ended(pid, created));
        assert!(
            process_ended(pid, created + 1),
            "another process has its id now"
        );
        assert!(process_ended(0xFFFF_FFF0, created));
    }

    #[test]
    fn the_helper_window_is_among_the_top_level_windows() {
        let helper = Helper::new();
        let windows = top_level_windows();
        let me = std::process::id();
        assert!(windows.contains(&(helper.handle(), me)), "{windows:?}");
        assert_eq!(find_window(&[me], &windows).and_then(window_pid), Some(me));
    }

    #[test]
    fn show_finds_a_window_of_a_verified_process() {
        let _helper = Helper::new();
        let me = std::process::id();
        // Windows may refuse to raise it for a process that isn't in front: that is
        // "permission denied", but the window itself was found.
        let got = show(&[me], &own_times());
        assert!(
            matches!(got, Ok(()) | Err(ActionError("permission denied"))),
            "{got:?}"
        );
    }

    #[test]
    fn show_refuses_what_it_cannot_verify() {
        let _helper = Helper::new();
        let me = std::process::id();
        let wrong = BTreeMap::from([(me.to_string(), 1)]);
        assert_eq!(show(&[me], &wrong), Err(ActionError::new("not found")));
        assert_eq!(
            show(&[me], &BTreeMap::new()),
            Err(ActionError::new("not found"))
        );
        assert_eq!(
            show(&[0xFFFF_FFF0], &own_times()),
            Err(ActionError::new("not found"))
        );
        assert_eq!(
            show(&[], &own_times()),
            Err(ActionError::new("not supported"))
        );
    }

    /// A window whose thread does not pump messages (this test thread) is "not responding" after
    /// five seconds; raising it must fail at once, before anything attaches to its input queue.
    #[test]
    fn a_window_that_does_not_answer_is_not_raised() {
        let helper = Helper::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        // SAFETY: a query about the window made above.
        while !unsafe { IsHungAppWindow(helper.0) }.as_bool() {
            assert!(Instant::now() < deadline, "the window never became hung");
            std::thread::sleep(Duration::from_millis(250));
        }
        let started = Instant::now();
        assert!(!raise_window(helper.handle()));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn the_foreground_window_has_an_owner() {
        // Nothing in front is possible (a locked screen); when there is a window it has an owner.
        if let Some(pid) = foreground_pid() {
            assert!(pid > 0);
        }
    }

    #[test]
    fn the_hook_sees_its_parents() {
        let chain = process_chain(12);
        assert!(
            !chain.contains(&std::process::id()),
            "its parents, not itself"
        );
        assert!(chain.len() <= 12);
        let times =
            bureau_core::claude::verified_times(std::process::id(), &chain, process_creation_time);
        assert!(times.len() <= chain.len());
    }
}
