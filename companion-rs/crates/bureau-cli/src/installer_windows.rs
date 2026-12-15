//! The Windows side of the installer helpers: closing a running tray by its window and its
//! program, and a shortcut that carries an AppUserModelID.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use bureau_core::installed::{AppStopper, StopResult, same_path};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, PROPERTYKEY, WAIT_OBJECT_0};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};
use windows::core::{BOOL, Interface, PCWSTR, PWSTR};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---- Closing a running tray ----------------------------------------------------------------

/// The full path of the program behind an open process handle (None if it can't be asked).
fn process_image(handle: HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` units.
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .is_ok()
    .then(|| String::from_utf16_lossy(&buf[..len as usize]))
}

/// A process handle that is closed when it goes out of scope.
struct Process(HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: a handle from OpenProcess, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Found<'a> {
    title: &'a str,
    class: Option<&'a str>,
    exe: &'a Path,
    /// Windows to close, each with the handle of the process that owns it. The handle that
    /// proved which program it is is the one waited on, so a process id reused in between
    /// can't redirect the wait (or the check).
    hits: Vec<(HWND, Process)>,
}

unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut Found` passed to EnumWindows below, alive for the call.
    let found = unsafe { &mut *(lparam.0 as *mut Found) };
    let mut text = [0u16; 256];
    // SAFETY: plain queries on a handle EnumWindows gave us, into our own buffers.
    let n = unsafe { GetWindowTextW(hwnd, &mut text) } as usize;
    if String::from_utf16_lossy(&text[..n]) != found.title {
        return BOOL(1);
    }
    if let Some(class) = found.class {
        let mut name = [0u16; 256];
        // SAFETY: as above.
        let n = unsafe { GetClassNameW(hwnd, &mut name) } as usize;
        if String::from_utf16_lossy(&name[..n]) != class {
            return BOOL(1);
        }
    }
    let mut pid = 0u32;
    // SAFETY: as above; `pid` is ours.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return BOOL(1);
    }
    // SAFETY: an ordinary open with query and wait rights; owned by `Process` from here on.
    let Ok(handle) = (unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    }) else {
        return BOOL(1);
    };
    let process = Process(handle);
    // The title alone proves nothing (anyone can name a window): the owning program must be
    // the very exe we were told about.
    if process_image(handle).is_some_and(|img| same_path(Path::new(&img), found.exe)) {
        found.hits.push((hwnd, process));
    }
    BOOL(1)
}

/// Closes the tray of one exe: finds top-level windows with `title` (and `class`, when given)
/// owned by a process whose image is `exe`, sends them `WM_CLOSE` and waits for that process to
/// end. A window of the same title that belongs to any other program is left alone. The class
/// is only checked when given (the installer does not give it): the program path is what
/// identifies the app.
pub struct WindowStopper {
    pub title: String,
    pub class: Option<String>,
    pub timeout: Duration,
}

impl AppStopper for WindowStopper {
    fn stop(&self, exe: &Path) -> StopResult {
        let mut found = Found {
            title: &self.title,
            class: self.class.as_deref(),
            exe,
            hits: Vec::new(),
        };
        // SAFETY: the callback only uses the pointer during this call.
        let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut found as *mut Found as isize)) };
        if found.hits.is_empty() {
            return StopResult::NotRunning;
        }
        let deadline = Instant::now() + self.timeout;
        for (hwnd, process) in &found.hits {
            // SAFETY: a plain post of the standard close message.
            let _ = unsafe { PostMessageW(Some(*hwnd), WM_CLOSE, Default::default(), LPARAM(0)) };
            let left = deadline.saturating_duration_since(Instant::now());
            // SAFETY: waits on the handle that was checked above.
            let waited = unsafe { WaitForSingleObject(process.0, left.as_millis() as u32) };
            if waited != WAIT_OBJECT_0 {
                return StopResult::StillRunning(format!(
                    "the program didn't end within {} s",
                    self.timeout.as_secs()
                ));
            }
        }
        StopResult::Stopped
    }
}

// ---- A shortcut with an AppUserModelID -----------------------------------------------------

/// PKEY_AppUserModel_ID: {9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}, 5.
const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
    pid: 5,
};

pub struct ShortcutSpec<'a> {
    pub lnk: &'a Path,
    pub target: &'a Path,
    pub arguments: &'a str,
    pub description: &'a str,
    pub aumid: &'a str,
}

struct ComScope(bool);
impl ComScope {
    fn new() -> Self {
        // SAFETY: balanced with `CoUninitialize` in `drop` when this call succeeded.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}
impl Drop for ComScope {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the successful `CoInitializeEx` above.
            unsafe { CoUninitialize() };
        }
    }
}

fn com(e: windows::core::Error) -> io::Error {
    io::Error::other(e.to_string())
}

/// Writes a `.lnk` whose target runs in its own folder and which names `aumid`, so Windows
/// attributes the app's toasts to it. Replaces a shortcut of the same name.
pub fn create_shortcut(spec: &ShortcutSpec<'_>) -> io::Result<()> {
    use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
    let _com = ComScope::new();
    // SAFETY: standard COM calls on interfaces created here; strings outlive their calls.
    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(com)?;
        let target = wide(&spec.target.to_string_lossy());
        link.SetPath(PCWSTR(target.as_ptr())).map_err(com)?;
        if let Some(dir) = spec.target.parent() {
            let dir = wide(&dir.to_string_lossy());
            link.SetWorkingDirectory(PCWSTR(dir.as_ptr()))
                .map_err(com)?;
        }
        if !spec.arguments.is_empty() {
            let args = wide(spec.arguments);
            link.SetArguments(PCWSTR(args.as_ptr())).map_err(com)?;
        }
        let description = wide(spec.description);
        link.SetDescription(PCWSTR(description.as_ptr()))
            .map_err(com)?;
        link.SetIconLocation(PCWSTR(target.as_ptr()), 0)
            .map_err(com)?;

        let store: IPropertyStore = link.cast().map_err(com)?;
        let aumid = wide(spec.aumid);
        let mut value =
            PROPVARIANT::from(String::from_utf16_lossy(&aumid[..aumid.len() - 1]).as_str());
        store
            .SetValue(&PKEY_APP_USER_MODEL_ID, &value)
            .map_err(com)?;
        store.Commit().map_err(com)?;
        let _ = PropVariantClear(&mut value);

        let file: IPersistFile = link.cast().map_err(com)?;
        if let Some(parent) = spec.lnk.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let lnk = wide(&spec.lnk.to_string_lossy());
        file.Save(PCWSTR(lnk.as_ptr()), true).map_err(com)?;
    }
    Ok(())
}

/// The AppUserModelID a `.lnk` carries (None if it has none).
pub fn shortcut_aumid(lnk: &Path) -> io::Result<Option<String>> {
    use windows::Win32::System::Com::STGM_READ;
    let _com = ComScope::new();
    // SAFETY: standard COM calls on interfaces created here; strings outlive their calls.
    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(com)?;
        let file: IPersistFile = link.cast().map_err(com)?;
        let path = wide(&lnk.to_string_lossy());
        file.Load(PCWSTR(path.as_ptr()), STGM_READ).map_err(com)?;
        let store: IPropertyStore = link.cast().map_err(com)?;
        let value = store.GetValue(&PKEY_APP_USER_MODEL_ID).map_err(com)?;
        Ok(Some(value.to_string()).filter(|s| !s.is_empty()))
    }
}
