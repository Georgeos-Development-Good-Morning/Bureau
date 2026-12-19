//! Runs the real exe (`Bureau.exe` beside this test, copied there by win-build.sh) with a
//! temporary config folder and no board, and talks to its hidden window the way the installer
//! does. Windows only; no real config, keychain or Run key is touched.
//!
//! The window is found by its title AND its process: the Python app has a window with the same
//! title, and a test that posted `WM_CLOSE` to whichever came first could quit the person's own
//! tray app.
#![cfg(windows)]

use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetParent, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_CLOSE, WM_ENDSESSION,
    WM_QUERYENDSESSION,
};
use windows::core::BOOL;

const TITLE: &str = "BureauCompanionTray";

fn exe() -> PathBuf {
    let beside = std::env::current_exe()
        .unwrap()
        .with_file_name("Bureau.exe");
    if beside.exists() {
        beside
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_bureau-app"))
    }
}

struct App {
    child: Child,
}

impl App {
    fn start(dir: &std::path::Path) -> Self {
        let child = Command::new(exe())
            .env("BUREAU_CONFIG_DIR", dir)
            .env("BUREAU_TOKEN", "test-token") // so nothing reads the real keychain
            .env_remove("RUST_LOG")
            .spawn()
            .expect("start Bureau.exe (run win-build.sh first)");
        Self { child }
    }

    fn id(&self) -> u32 {
        self.child.id()
    }

    fn wait_exit(&mut self, within: Duration) -> Option<std::process::ExitStatus> {
        let end = Instant::now() + within;
        while Instant::now() < end {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    fn window(&self, within: Duration) -> Option<HWND> {
        let end = Instant::now() + within;
        while Instant::now() < end {
            if let Some(h) = find_window(self.id()) {
                return Some(h);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Search<'a> {
    pid: u32,
    title: &'a str,
    found: Option<isize>,
}

unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut Search` passed to EnumWindows below, alive for the call.
    let search = unsafe { &mut *(lparam.0 as *mut Search<'_>) };
    let mut pid = 0u32;
    // SAFETY: plain queries on a window handle EnumWindows gave us.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == search.pid {
        let mut buf = [0u16; 64];
        // SAFETY: as above; the buffer is ours.
        let n = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
        if String::from_utf16_lossy(&buf[..n]) == search.title {
            search.found = Some(hwnd.0 as isize);
            return BOOL(0);
        }
    }
    BOOL(1)
}

/// A top-level window of process `pid` with this title. EnumWindows lists only top-level
/// windows, so finding the tray's window also proves it is not a message-only window.
fn find_titled(pid: u32, title: &str) -> Option<HWND> {
    let mut search = Search {
        pid,
        title,
        found: None,
    };
    // SAFETY: the callback only uses the pointer during this call.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut search as *mut Search<'_> as isize)) };
    search.found.map(|h| HWND(h as *mut _))
}

fn find_window(pid: u32) -> Option<HWND> {
    find_titled(pid, TITLE)
}

fn wait_for(what: &str, within: Duration, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + within;
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn temp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn wm_close_ends_the_app_with_exit_code_zero_within_three_seconds() {
    let dir = temp();
    let mut app = App::start(dir.path());
    let hwnd = app
        .window(Duration::from_secs(20))
        .expect("the hidden window appears");
    // SAFETY: plain queries.
    unsafe {
        assert!(!IsWindowVisible(hwnd).as_bool(), "it is never shown");
        assert!(
            GetParent(hwnd).is_err() || GetParent(hwnd).unwrap().0.is_null(),
            "top-level"
        );
        PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
    }
    let status = app
        .wait_exit(Duration::from_secs(3))
        .expect("exits within 3 s");
    assert_eq!(status.code(), Some(0));
}

#[test]
fn a_windows_shutdown_is_agreed_to_and_ends_the_app_cleanly() {
    let dir = temp();
    let mut app = App::start(dir.path());
    let hwnd = app
        .window(Duration::from_secs(20))
        .expect("the hidden window appears");
    let mut result = 0usize;
    // SAFETY: SendMessageTimeoutW with a window of the child; `result` outlives the call.
    unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_QUERYENDSESSION,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            2000,
            Some(&mut result),
        );
    }
    assert_eq!(result, 1, "WM_QUERYENDSESSION is answered yes");
    assert!(
        app.wait_exit(Duration::from_millis(300)).is_none(),
        "asking is not ending"
    );
    // A cancelled shutdown (wParam 0) changes nothing.
    // SAFETY: as above.
    unsafe {
        PostMessageW(Some(hwnd), WM_ENDSESSION, WPARAM(0), LPARAM(0)).unwrap();
    }
    assert!(
        app.wait_exit(Duration::from_millis(500)).is_none(),
        "a cancelled end is not an end"
    );
    // SAFETY: as above.
    unsafe {
        PostMessageW(Some(hwnd), WM_ENDSESSION, WPARAM(1), LPARAM(0)).unwrap();
    }
    let status = app
        .wait_exit(Duration::from_secs(3))
        .expect("exits within 3 s");
    assert_eq!(status.code(), Some(0));
}

#[test]
fn a_second_launch_for_the_same_config_folder_leaves_quietly() {
    let dir = temp();
    let mut first = App::start(dir.path());
    first
        .window(Duration::from_secs(20))
        .expect("the first one is up");
    let mut second = App::start(dir.path());
    let status = second
        .wait_exit(Duration::from_secs(10))
        .expect("the second exits by itself");
    assert_eq!(status.code(), Some(0));
    assert!(
        first.child.try_wait().unwrap().is_none(),
        "the first keeps running"
    );
    assert!(find_window(second.id()).is_none());
    // ...after asking it to open its settings window (WebView2 starts now).
    let pid = first.id();
    wait_for("the settings window opens", Duration::from_secs(20), || {
        find_titled(pid, "Bureau").is_some()
    });
    // Closing it destroys it and leaves the tray running. The window exists before its web view
    // does, and a close sent in between waits until WebView2 has started: 6.5 to 8.6 s the first
    // time on ten fresh CI runners (2026-12-18), more with the other tests' apps starting too.
    let settings = find_titled(pid, "Bureau").unwrap();
    // SAFETY: plain post.
    unsafe { PostMessageW(Some(settings), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
    wait_for(
        "the settings window closes",
        Duration::from_secs(60),
        || find_titled(pid, "Bureau").is_none(),
    );
    assert!(
        first.child.try_wait().unwrap().is_none(),
        "closing the window does not end the tray"
    );
    assert!(
        find_window(pid).is_some(),
        "the hidden window is still there"
    );
}

#[test]
fn it_does_not_run_beside_another_companion_holding_the_lock() {
    use bureau_core::lock::{InstanceLock, LOCK_NAME};
    let dir = temp();
    let other = InstanceLock::acquire(&dir.path().join(LOCK_NAME))
        .unwrap()
        .unwrap();
    let mut app = App::start(dir.path());
    let hwnd = app
        .window(Duration::from_secs(20))
        .expect("the tray itself still starts");
    std::thread::sleep(Duration::from_secs(1));
    // the lock is still the other one's: the app never took it
    assert!(
        InstanceLock::acquire(&dir.path().join(LOCK_NAME))
            .unwrap()
            .is_none()
    );
    drop(other);
    // SAFETY: plain post.
    unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
    assert_eq!(
        app.wait_exit(Duration::from_secs(3)).expect("exits").code(),
        Some(0)
    );
}
