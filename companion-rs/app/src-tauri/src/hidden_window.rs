//! The hidden top-level window titled `BureauCompanionTray` (spec: antivirus hygiene).
//!
//! The installer and uninstaller close the app by finding this window and sending `WM_CLOSE`,
//! so it never needs `taskkill /F`; Windows sends `WM_QUERYENDSESSION` and `WM_ENDSESSION` to
//! top-level windows when it shuts down or signs out. It is a normal top-level window that is
//! never shown, not a message-only window: `FindWindow` does not see those.
//!
//! It also takes one registered message, "open the settings window": a second launch of the app
//! (the Start menu entry again) sends it to the instance that is already running and leaves.
//! The message's name carries the single-instance name, so it reaches only the instance of the
//! same config folder (the Python app's window has the same title and ignores it).

use std::io;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumWindows, GetMessageW, GetWindowTextW,
    MSG, PostMessageW, RegisterClassExW, RegisterWindowMessageW, TranslateMessage, WM_CLOSE,
    WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};
use windows::core::BOOL;
use windows::core::{PCWSTR, w};

pub const TITLE: &str = "BureauCompanionTray";

/// What to do when Windows or the installer asks the app to end (the app's clean exit).
static ON_QUIT: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
static ON_OPEN: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
/// The registered "open settings" message of this instance (0 until `spawn`).
static OPEN_MESSAGE: AtomicU32 = AtomicU32::new(0);

fn register_open_message(instance: &str) -> u32 {
    let name: Vec<u16> = format!("BureauCompanionOpenSettings-{instance}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: NUL-terminated name that outlives the call.
    unsafe { RegisterWindowMessageW(PCWSTR(name.as_ptr())) }
}

/// Whether this message asks the app to end now.
pub fn ends_the_app(msg: u32, wparam: usize) -> bool {
    msg == WM_CLOSE || (msg == WM_ENDSESSION && wparam != 0)
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_QUERYENDSESSION {
        return LRESULT(1); // yes, it is fine to end the session; nothing is unsaved
    }
    let open = OPEN_MESSAGE.load(Ordering::Relaxed);
    if open != 0 && msg == open {
        if let Some(open) = ON_OPEN.get() {
            open();
        }
        return LRESULT(0);
    }
    if ends_the_app(msg, wparam.0) {
        if let Some(quit) = ON_QUIT.get() {
            quit();
        }
        return LRESULT(0);
    }
    // SAFETY: the default handler, with this callback's own arguments.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Creates the window and runs its message loop on its own thread. `on_quit` ends the app,
/// `on_open` shows the settings window. `instance` is the single-instance name.
pub fn spawn(
    instance: &str,
    on_quit: impl Fn() + Send + Sync + 'static,
    on_open: impl Fn() + Send + Sync + 'static,
) -> io::Result<()> {
    let _ = ON_QUIT.set(Box::new(on_quit));
    let _ = ON_OPEN.set(Box::new(on_open));
    OPEN_MESSAGE.store(register_open_message(instance), Ordering::Relaxed);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("bureau-quit-window".into())
        .spawn(move || {
            let made = create();
            let ok = made.is_ok();
            let _ = tx.send(made);
            if ok {
                message_loop();
            }
        })?;
    rx.recv()
        .map_err(|_| io::Error::other("the window thread ended"))?
}

struct Search {
    msg: u32,
    sent: bool,
}

unsafe extern "system" fn tell(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut Search` passed to EnumWindows below, alive for the call.
    let search = unsafe { &mut *(lparam.0 as *mut Search) };
    let mut buf = [0u16; 64];
    // SAFETY: a plain query on a window handle EnumWindows gave us; the buffer is ours.
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    if String::from_utf16_lossy(&buf[..n]) == TITLE
        // SAFETY: a plain post of a registered message nothing else handles.
        && unsafe { PostMessageW(Some(hwnd), search.msg, WPARAM(0), LPARAM(0)) }.is_ok()
    {
        search.sent = true;
    }
    BOOL(1)
}

/// Asks the instance already running for `instance` to open its settings window. True if a
/// window of that title took the message.
pub fn ask_running_instance_to_open_settings(instance: &str) -> bool {
    let mut search = Search {
        msg: register_open_message(instance),
        sent: false,
    };
    // SAFETY: the callback only uses the pointer during this call.
    let _ = unsafe { EnumWindows(Some(tell), LPARAM(&mut search as *mut Search as isize)) };
    search.sent
}

fn create() -> io::Result<()> {
    let class = w!("BureauCompanionTrayWindow");
    // SAFETY: standard window-class registration and creation with static strings; the window
    // procedure is a `'static` function.
    unsafe {
        let module =
            GetModuleHandleW(PCWSTR::null()).map_err(|e| io::Error::other(e.to_string()))?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: module.into(),
            lpszClassName: class,
            hbrBackground: HBRUSH::default(),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(io::Error::last_os_error());
        }
        let title: Vec<u16> = TITLE.encode_utf16().chain(std::iter::once(0)).collect();
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED, // top-level, and never shown
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )
        .map_err(|e| io::Error::other(e.to_string()))?;
    }
    Ok(())
}

fn message_loop() {
    let mut msg = MSG::default();
    // SAFETY: the usual loop over this thread's own queue.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_and_a_confirmed_end_of_session_end_the_app() {
        assert!(ends_the_app(WM_CLOSE, 0));
        assert!(ends_the_app(WM_ENDSESSION, 1));
        assert!(
            !ends_the_app(WM_ENDSESSION, 0),
            "a cancelled shutdown is not an end"
        );
        assert!(!ends_the_app(WM_QUERYENDSESSION, 1));
        assert!(!ends_the_app(0x0001, 0));
    }
}
