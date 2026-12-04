//! Windows-only checks of the installer helpers against the real OS, on harmless things only:
//! a registry key under `HKCU\Software\BureauTest`, shortcuts in a temp folder, and a window this
//! test creates itself (with a unique title, never the tray's real one). Built in WSL with
//! `scripts/win-test.sh bureau-cli` and run from `target\win\f\`.
#![cfg(windows)]

use std::path::Path;
use std::time::{Duration, Instant};

use bureau_cli::installer_windows::{
    HkcuRegistry, ShortcutSpec, WindowStopper, create_shortcut, shortcut_aumid,
};
use bureau_core::migrate::{AppStopper, Registry, StopResult};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, PostQuitMessage,
    RegisterClassExW, TranslateMessage, WM_CLOSE, WNDCLASSEXW, WS_OVERLAPPED,
};
use windows::core::{PCWSTR, w};

#[test]
fn the_registry_wrapper_reads_writes_lists_and_deletes() {
    let mut reg = HkcuRegistry::under_test_root(&format!("reg-{}", std::process::id()));
    assert_eq!(reg.read(r"A\B", "x"), None);
    reg.write(r"A\B", "x", "1").unwrap();
    reg.write(r"A\B", "y", r#""C:\p q\Bureau.exe""#).unwrap();
    assert_eq!(reg.read(r"A\B", "y").unwrap(), r#""C:\p q\Bureau.exe""#);
    let mut values = reg.values(r"A\B");
    values.sort();
    assert_eq!(values.len(), 2);
    assert_eq!(values[0], ("x".to_string(), "1".to_string()));
    reg.delete_value(r"A\B", "x").unwrap();
    reg.delete_value(r"A\B", "nope").unwrap();
    assert_eq!(reg.read(r"A\B", "x"), None);
    reg.delete_key(r"A\B").unwrap();
    reg.delete_key(r"A\B").unwrap(); // already gone is fine
    assert!(reg.values(r"A\B").is_empty());
    reg.remove_test_tree();
}

#[test]
fn a_shortcut_carries_its_target_and_app_user_model_id() {
    let dir = tempfile::tempdir().unwrap();
    let lnk = dir.path().join("Start/Bureau.lnk");
    let target = dir.path().join("Bureau.exe");
    std::fs::write(&target, b"x").unwrap();
    let spec = ShortcutSpec {
        lnk: &lnk,
        target: &target,
        arguments: "",
        description: "Bureau companion",
        aumid: "dev.bureau.companion",
    };
    create_shortcut(&spec).unwrap();
    assert!(lnk.is_file());
    assert_eq!(
        shortcut_aumid(&lnk).unwrap().as_deref(),
        Some("dev.bureau.companion")
    );
    create_shortcut(&spec).unwrap(); // replaces
}

// ---- closing a tray by window and program --------------------------------------------------

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_CLOSE {
        // SAFETY: ends this thread's message loop.
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    // SAFETY: the default handler with this callback's own arguments.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// Run as a child of the next test: makes a top-level window with the title in
/// `BUREAU_TEST_WINDOW`, writes a ready file, and exits cleanly on WM_CLOSE. Does nothing in a
/// normal run.
#[test]
fn child_window() {
    let (Some(title), Some(ready)) = (
        std::env::var_os("BUREAU_TEST_WINDOW"),
        std::env::var_os("BUREAU_TEST_READY"),
    ) else {
        return;
    };
    let title: Vec<u16> = title
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: standard class registration, window creation and message loop on this thread.
    unsafe {
        let module = GetModuleHandleW(PCWSTR::null()).unwrap();
        let class = w!("BureauInstallerTestWindow");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: module.into(),
            lpszClassName: class,
            ..Default::default()
        };
        assert_ne!(RegisterClassExW(&wc), 0);
        CreateWindowExW(
            Default::default(),
            class,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )
        .unwrap();
        std::fs::write(ready, b"ready").unwrap();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn stopper(title: &str, class: Option<&str>) -> WindowStopper {
    WindowStopper {
        title: title.into(),
        class: class.map(String::from),
        timeout: Duration::from_secs(10),
    }
}

#[test]
fn the_stopper_closes_only_the_window_of_the_program_it_was_told() {
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready");
    let title = format!("BureauInstallerTest-{}", std::process::id());
    let me = std::env::current_exe().unwrap();
    let mut child = std::process::Command::new(&me)
        .args(["--exact", "child_window", "--test-threads=1"])
        .env("BUREAU_TEST_WINDOW", &title)
        .env("BUREAU_TEST_READY", &ready)
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !ready.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the child never made its window"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // The same title, but another program's path: the window is left alone.
    let other = Path::new(r"C:\definitely\not\this\Bureau.exe");
    assert_eq!(stopper(&title, None).stop(other), StopResult::NotRunning);
    // The right program, the wrong class: left alone.
    assert_eq!(
        stopper(&title, Some("SomeOtherClass")).stop(&me),
        StopResult::NotRunning
    );
    assert!(
        child.try_wait().unwrap().is_none(),
        "the child is still running"
    );

    // The right program and class: closed, and the process ends cleanly.
    let result = stopper(&title, Some("BureauInstallerTestWindow")).stop(&me);
    assert_eq!(result, StopResult::Stopped);
    assert!(child.wait().unwrap().success());
    // And now there is nothing to close.
    assert_eq!(stopper(&title, None).stop(&me), StopResult::NotRunning);
}
