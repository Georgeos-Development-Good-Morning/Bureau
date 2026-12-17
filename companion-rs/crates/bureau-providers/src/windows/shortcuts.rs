//! Shortcuts through the Windows API. No keyboard hook: `SendInput` for keys, Explorer's
//! `IShellDispatch2::ShellExecute` for an app or URL (`ShellExecuteExW` as the fallback),
//! `CreateProcessW` for a command line. We never start `cmd.exe` ourselves:
//! a command's program must be an `.exe` or `.com`, and an `app` given as an absolute path must
//! be a program, a `.lnk` or a folder. A bare app name or a URL is the shell's to resolve.
//!
//! The tests here only build arguments and map errors, or start nothing (a program that does
//! not exist): none of them locks the screen, types, or opens anything.

use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::Once;

use bureau_core::actions::ActionError;
use bureau_core::secrets::SECRETS;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation,
};
use windows::Win32::Storage::FileSystem::{SearchPathW, SetSearchPathMode};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoUninitialize, IDispatch, IServiceProvider,
};
use windows::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW};
use windows::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::WindowsProgramming::{
    BASE_SEARCH_PATH_ENABLE_SAFE_SEARCHMODE, BASE_SEARCH_PATH_PERMANENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VkKeyScanW,
};
use windows::Win32::UI::Shell::{
    CSIDL_DESKTOP, IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NO_CONSOLE, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
    SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellExecuteExW,
    ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{BSTR, Interface, PCWSTR, PWSTR, w};

use crate::keys::key_events;
use crate::launch::{
    app_path_allowed, check_command_line, env_block, has_stream_marker, is_absolute_windows,
    is_bare_name, is_native_program, search_dirs, vk_if_unshifted,
};
use crate::shortcut::{ShortcutRunner, UrlOpener, first_arg};

pub struct WindowsShortcuts;

/// Opens a folder in Explorer. The settings window never names it: the app builds the path.
pub fn open_folder(dir: &Path) -> Result<(), ActionError> {
    let text = dir.to_str().ok_or_else(|| ActionError::new("failed"))?;
    if !dir.is_dir() || !is_absolute_windows(text) || text.chars().any(char::is_control) {
        return Err(ActionError::new("not supported"));
    }
    // With a trailing separator, or the shell may start a sibling `bureau.cmd` or `bureau.exe`.
    shell_open(&crate::launch::folder_target(text))
}

/// Opens a `.toml` file with whatever the person opens such files with (the shell's "open"
/// verb; Windows asks which program if there is none). See `launch::document_allowed`.
pub fn open_document(file: &Path) -> Result<(), ActionError> {
    let text = file.to_str().ok_or_else(|| ActionError::new("failed"))?;
    if !file.is_file() || !crate::launch::document_allowed(text) {
        return Err(ActionError::new("not supported"));
    }
    shell_open(text)
}

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The board's reason for a Win32 error: a raw error code, or the same wrapped in an HRESULT
/// (`0x8007xxxx`, which is what the `windows` crate's `Error::code()` holds).
fn reason_for(code: u32) -> ActionError {
    let raw = if code >> 16 == 0x8007 {
        code & 0xFFFF
    } else {
        code
    };
    ActionError::new(match raw {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => "not found",
        _ => "failed",
    })
}

/// The working folder given to the shell, NUL-terminated: the target's own folder when it is an
/// absolute path, else the system folder. Never the current folder, never the application's.
fn shell_directory(target: &str) -> Vec<u16> {
    if is_absolute_windows(target) {
        let p = Path::new(target);
        let dir = if p.is_dir() { Some(p) } else { p.parent() };
        if let Some(d) = dir.and_then(Path::to_str) {
            return wide(d);
        }
    }
    wide(&system_dir().unwrap_or_else(|| r"C:\Windows\System32".into()))
}

/// Opens an app, a path, a URL or a scheme ("notepad", "spotify:", "ms-settings:") with the shell's
/// "open" verb. The target is one string handed to the shell API, never to a command interpreter.
///
/// It is started through Explorer (`explorer_open`), so the new process is Explorer's child and
/// not ours. That matters when the companion runs in a terminal: an Electron program such as VS
/// Code calls `AttachConsole(ATTACH_PARENT_PROCESS)` at startup, and as its parent we would give
/// it our console, where it prints its logs and node warnings. `SEE_MASK_NO_CONSOLE` and
/// non-inheritable std handles don't help, since that attach looks at the parent process, not at
/// handles. If Explorer can't do it (not running, or it refuses), `ShellExecuteExW` is the
/// fallback: it works, but a program started that way can share our console.
///
/// The shell wants COM, which a pool thread has not set up: the call gets a thread of its own
/// (apartment-threaded, no OLE1 DDE), joined here. The caller's worker gate and time limit
/// therefore still cover it.
fn shell_open(target: &str) -> Result<(), ActionError> {
    let dir = shell_directory(target);
    let target = target.to_owned();
    std::thread::Builder::new()
        .name("bureau-shell-open".into())
        .spawn(move || shell_open_here(&target, &dir))
        .map_err(|_| ActionError::new("failed"))?
        .join()
        .unwrap_or_else(|_| Err(ActionError::new("failed")))
}

/// What `IShellDispatch2::ShellExecute(file, args, dir, operation, show)` is given. `args` is
/// empty when there are none (a missing argument is an empty VARIANT, not an empty string).
struct ShellExecuteCall {
    file: BSTR,
    args: VARIANT,
    dir: VARIANT,
    operation: VARIANT,
    show: VARIANT,
}

/// The call's arguments from the target, an optional argument string and the working folder
/// (NUL-terminated UTF-16, as `shell_directory` makes it). The verb is "open" and the window is
/// shown normally, as in the `ShellExecuteExW` path.
fn shell_execute_call(target: &str, args: Option<&str>, dir: &[u16]) -> ShellExecuteCall {
    let dir = dir.strip_suffix(&[0]).unwrap_or(dir);
    ShellExecuteCall {
        file: BSTR::from(target),
        args: args.map_or_else(VARIANT::default, VARIANT::from),
        dir: VARIANT::from(BSTR::from_wide(dir)),
        operation: VARIANT::from("open"),
        show: VARIANT::from(SW_SHOWNORMAL.0),
    }
}

/// Explorer's own `IShellDispatch2`, found as Raymond Chen describes ("How can I launch an
/// unelevated process from my elevated process"): the desktop's shell window, its top-level
/// browser, the active view, the view's background object and that object's `Application`.
/// Calling `ShellExecute` on it runs in Explorer, which becomes the new process's parent.
fn explorer_dispatch() -> windows::core::Result<IShellDispatch2> {
    // SAFETY: COM calls on this thread, which is initialised; every pointer passed is to a local
    // that outlives its call.
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let location = VARIANT::from(CSIDL_DESKTOP as i32);
        let root = VARIANT::default();
        let mut hwnd = 0i32;
        // No desktop window (Explorer is not running) is an error here, which sends the caller
        // to its fallback.
        let desktop: IDispatch =
            windows.FindWindowSW(&location, &root, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
        let provider: IServiceProvider = desktop.cast()?;
        let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser)?;
        let view = browser.QueryActiveShellView()?;
        let background: IDispatch = view.GetItemObject(SVGIO_BACKGROUND)?;
        let background: IShellFolderViewDual = background.cast()?;
        background.Application()?.cast()
    }
}

/// `ShellExecute` through Explorer (see `explorer_dispatch`). There is no process handle and the
/// error says little, so the only thing known afterwards is that the call returned S_OK. Needs a
/// COM-initialised thread.
fn explorer_open(target: &str, args: Option<&str>, dir: &[u16]) -> windows::core::Result<()> {
    let call = shell_execute_call(target, args, dir);
    let shell = explorer_dispatch()?;
    // SAFETY: the BSTR and VARIANTs are valid and live until after the call.
    unsafe {
        shell.ShellExecute(
            &call.file,
            &call.args,
            &call.dir,
            &call.operation,
            &call.show,
        )
    }
}

fn shell_open_here(target: &str, dir: &[u16]) -> Result<(), ActionError> {
    // SAFETY: balanced below; this thread does nothing else with COM.
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    if init.is_err() {
        tracing::debug!("CoInitializeEx: {init:?}");
        return Err(ActionError::new("failed"));
    }
    let result = match explorer_open(target, None, dir) {
        Ok(()) => Ok(()),
        Err(e) => {
            static LOGGED: Once = Once::new();
            LOGGED.call_once(|| {
                tracing::warn!(
                    "couldn't start a program through Explorer ({e}); using ShellExecuteExW, \
                     which can let a program share the companion's console"
                );
            });
            shell_execute_ex(target, dir)
        }
    };
    // SAFETY: pairs the successful CoInitializeEx above.
    unsafe { CoUninitialize() };
    result
}

/// The fallback: `ShellExecuteExW` with "open". `SEE_MASK_FLAG_NO_UI` keeps Windows from popping
/// its own error box; `SEE_MASK_NOASYNC` makes it finish its work before the call returns, so
/// nothing is left running on a thread that is about to end. Its error is the precise one
/// (`not found` for a missing file), which is why a failed Explorer call ends up here.
fn shell_execute_ex(target: &str, dir: &[u16]) -> Result<(), ActionError> {
    let file = wide(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // SEE_MASK_NO_CONSOLE: a console program gets a console of its own instead of ours, so
        // it can't write its output into the companion's window.
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC | SEE_MASK_NO_CONSOLE,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: PCWSTR(dir.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` is fully initialised and `file` outlives the call.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| reason_for(e.code().0 as u32))
}

/// Everything down in the order given, then everything up in reverse (see `key_events`).
fn build_inputs(vks: &[u8]) -> Vec<INPUT> {
    key_events(vks)
        .into_iter()
        .map(|e| {
            let mut flags = KEYBD_EVENT_FLAGS(0);
            if e.up {
                flags |= KEYEVENTF_KEYUP;
            }
            if e.extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(u16::from(e.vk)),
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            }
        })
        .collect()
}

/// The key-up events of a combo made by `build_inputs`: its second half. Sent again when
/// `SendInput` took only part of the combo, so no key stays held down.
fn key_up_half(inputs: &[INPUT]) -> Vec<INPUT> {
    inputs[inputs.len() / 2..].to_vec()
}

fn dir_from(f: unsafe fn(Option<&mut [u16]>) -> u32) -> Option<String> {
    let mut buf = [0u16; 512];
    // SAFETY: a buffer of the length given.
    let n = unsafe { f(Some(&mut buf)) } as usize;
    (n > 0 && n < buf.len()).then(|| String::from_utf16_lossy(&buf[..n]))
}

fn system_dir() -> Option<String> {
    dir_from(GetSystemDirectoryW)
}

fn windows_dir() -> Option<String> {
    dir_from(GetWindowsDirectoryW)
}

/// Called once at startup (`bureau run`), before anything is launched. It sets the process's
/// search mode to "safe" for good (the current folder comes after the system folders wherever
/// Windows searches with its default path), and moves the working folder to the system folder,
/// so a relative path or a program name can never find a file in a folder an attacker may write
/// to. Program names of our own are looked up with an explicit list of folders (`resolve_program`),
/// which holds neither the current folder nor the application's.
pub fn harden_process() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Our std handles are the console's, and inheritable: take the flag off, so nothing we
        // start (ShellExecuteExW decides for itself what it passes on) can be handed them.
        for std in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: plain queries and a flag change on handles the process owns; no handle is
            // closed. A missing or invalid handle (no console) just fails, which is fine.
            unsafe {
                if let Ok(h) = GetStdHandle(std) {
                    let _ = SetHandleInformation(h, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
                }
            }
        }
        // SAFETY: a process-wide flag, set once.
        if let Err(e) = unsafe {
            SetSearchPathMode(BASE_SEARCH_PATH_ENABLE_SAFE_SEARCHMODE | BASE_SEARCH_PATH_PERMANENT)
        } {
            tracing::debug!("SetSearchPathMode: {e}");
        }
        match system_dir() {
            Some(dir) => {
                if let Err(e) = std::env::set_current_dir(&dir) {
                    tracing::warn!("couldn't move the working folder to the system folder: {e}");
                }
            }
            None => tracing::warn!("couldn't find the system folder"),
        }
    });
}

/// The folders a program name is looked up in, as `SearchPathW` wants them (`;`-separated).
fn search_path() -> Vec<u16> {
    let path = std::env::var_os("PATH")
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dirs = search_dirs(
        &system_dir().unwrap_or_default(),
        &windows_dir().unwrap_or_default(),
        &path,
    );
    wide(&dirs.join(";"))
}

/// The file `name` (a program from a command line) is, or None: an absolute path as given if
/// it is a file, a bare name looked up by `SearchPathW` in the folders of `search_path` only
/// (".exe" added when it has no extension). A relative path (`tools\x.exe`) is not looked up
/// at all. `create_process` then requires the result to be an `.exe` or `.com`.
fn resolve_program(name: &str) -> Option<Vec<u16>> {
    let found = if is_absolute_windows(name) {
        Path::new(name).is_file().then(|| wide(name))?
    } else if is_bare_name(name) {
        let name_w = wide(name);
        let dirs = search_path();
        // An empty list would make SearchPathW fall back to its own default order.
        if dirs.len() <= 1 {
            return None;
        }
        let mut buf = vec![0u16; 32_768];
        // SAFETY: NUL-terminated inputs and a buffer of the length given.
        let n = unsafe {
            SearchPathW(
                PCWSTR(dirs.as_ptr()),
                PCWSTR(name_w.as_ptr()),
                w!(".exe"),
                Some(&mut buf),
                None,
            )
        } as usize;
        if n == 0 || n >= buf.len() {
            return None;
        }
        buf.truncate(n);
        buf.push(0);
        buf
    } else {
        return None;
    };
    Some(found)
}

/// The environment of this process as `CreateProcessW` wants it, without the companion's
/// secrets. (They were already taken out of the environment at startup; this is the second
/// line, for anything that set one later.)
fn child_environment() -> Vec<u16> {
    let vars: Vec<(Vec<u16>, Vec<u16>)> = std::env::vars_os()
        .map(|(k, v)| (k.encode_wide().collect(), v.encode_wide().collect()))
        .collect();
    let secrets: Vec<&str> = SECRETS.iter().map(|s| s.env).collect();
    env_block(&vars, &secrets)
}

/// Creation flags of a `command`. `CREATE_NO_WINDOW` and not `DETACHED_PROCESS`: a console program
/// then runs with a hidden console of its own, so it has nowhere of ours to write to, and what it
/// starts in turn shares that hidden console instead of each opening a visible one (which is what
/// a detached program's children do). A GUI program is not affected by either flag. The Python
/// companion used a bare `Popen` (no flags, console inherited): that was the bug, not a model.
/// `CREATE_UNICODE_ENVIRONMENT` because the environment block is UTF-16.
fn command_creation_flags() -> PROCESS_CREATION_FLAGS {
    CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT
}

/// `CreateProcessW` on the line, whole: no `cmd.exe`, nothing re-parses `&` or `|`. The program
/// is the line's first word (by the `CommandLineToArgvW` rules), resolved here and passed as
/// the application name, so Windows never guesses it from the line. An unquoted
/// `C:\Program Files\X\x.exe` is refused up front (`check_command_line`): it would otherwise
/// be looked for as `C:\Program`. The program must be an `.exe` or `.com`: a `.bat` or `.cmd`
/// is run by `cmd.exe`, which reads `&`, `|` and `%VAR%` in the line. It starts in its own
/// folder and without the companion's secrets in its environment. We don't wait for it.
fn create_process(line: &str) -> Result<(), ActionError> {
    check_command_line(line)?;
    let program = first_arg(line)
        .and_then(|p| resolve_program(&p))
        .ok_or_else(|| ActionError::new("not found"))?;
    let program_text = String::from_utf16_lossy(&program[..program.len() - 1]);
    if has_stream_marker(&program_text) {
        tracing::warn!("a command's program path has a stream marker (`:`): not started");
        return Err(ActionError::new("not supported"));
    }
    if !is_native_program(&program_text) {
        tracing::warn!("a command's program is not an .exe or .com: not started");
        return Err(ActionError::new("not supported"));
    }
    let folder = Path::new(&program_text)
        .parent()
        .and_then(Path::to_str)
        .map_or_else(|| wide(&system_dir().unwrap_or_default()), wide);
    let environment = child_environment();
    let mut command = wide(line); // CreateProcessW may write into this buffer
    // No std handles are passed (no STARTF_USESTDHANDLES, and `false` below for inheritance).
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: a mutable NUL-terminated line, a NUL-terminated Unicode environment block (the
    // flag says so), initialised structs, handles closed below.
    let started = unsafe {
        CreateProcessW(
            PCWSTR(program.as_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false, // bInheritHandles: the child gets none of our handles, std ones included
            command_creation_flags(),
            Some(environment.as_ptr().cast::<c_void>()),
            PCWSTR(folder.as_ptr()),
            &startup,
            &mut process,
        )
    };
    match started {
        Ok(()) => {
            // SAFETY: the two handles CreateProcess just gave us.
            unsafe {
                let _ = CloseHandle(process.hThread);
                let _ = CloseHandle(process.hProcess);
            }
            Ok(())
        }
        Err(e) => Err(reason_for(e.code().0 as u32)),
    }
}

/// The same `ShellExecuteW` a `url` shortcut uses, for a page the companion built itself. Checked
/// again here, whoever the caller: `ShellExecuteW` "open" runs a path or a `file:` target, so only
/// an https web page gets through.
impl UrlOpener for WindowsShortcuts {
    fn open_url(&self, url: &str) -> Result<(), ActionError> {
        let url = crate::shortcut::check_url(url)?;
        if !url.to_ascii_lowercase().starts_with("https://") {
            return Err(ActionError::new("failed"));
        }
        shell_open(url)
    }
}

impl ShortcutRunner for WindowsShortcuts {
    fn vk_for_char(&self, c: char) -> Option<u8> {
        let mut units = [0u16; 2];
        if c.encode_utf16(&mut units).len() != 1 {
            return None;
        }
        // SAFETY: plain lookup in the current keyboard layout.
        let scanned = unsafe { VkKeyScanW(units[0]) };
        let vk = vk_if_unshifted(scanned);
        if vk.is_none() && scanned != -1 && (scanned & 0xFF) != 0xFF {
            // Python's runner pressed the bare key here; that is a different combo. Refuse.
            tracing::warn!(
                "the key {:?} needs Shift (or Ctrl/Alt) on this keyboard layout: write the combo with the key itself (for example `equal` instead of `plus`)",
                c
            );
        }
        vk
    }

    fn send_keys(&self, vks: &[u8]) -> Result<(), ActionError> {
        let inputs = build_inputs(vks);
        // SAFETY: a slice of fully initialised INPUTs and their real size.
        let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        if sent as usize == inputs.len() {
            return Ok(());
        }
        if sent > 0 {
            // Some key-downs went through (and no key-ups): release every key of the combo.
            let ups = key_up_half(&inputs);
            // SAFETY: as above.
            let released = unsafe { SendInput(&ups, size_of::<INPUT>() as i32) };
            if released as usize != ups.len() {
                static LOGGED: Once = Once::new();
                LOGGED.call_once(|| {
                    tracing::warn!("couldn't release every key of a combo: one may stay held down");
                });
            }
        }
        Err(ActionError::new("permission denied"))
    }

    fn open_url(&self, url: &str) -> Result<(), ActionError> {
        shell_open(url)
    }

    fn open_app(&self, app: &str) -> Result<(), ActionError> {
        if is_absolute_windows(app) && !app_path_allowed(app, Path::new(app).is_dir()) {
            tracing::warn!("an app path is not a program, a .lnk or a folder: not started");
            return Err(ActionError::new("not supported"));
        }
        // A folder gets a trailing separator, or a sibling program of the same name would run.
        if is_absolute_windows(app) && Path::new(app).is_dir() {
            return shell_open(&crate::launch::folder_target(app));
        }
        shell_open(app)
    }

    fn run_command(&self, line: &str) -> Result<(), ActionError> {
        create_process(line)
    }

    fn lock(&self) -> Result<(), ActionError> {
        // SAFETY: no arguments.
        unsafe { LockWorkStation() }.map_err(|_| ActionError::new("permission denied"))
    }

    fn mic_muted(&self) -> Option<bool> {
        super::volume::mic_muted()
    }

    fn toggle_mic(&self) -> Result<(), ActionError> {
        match super::volume::toggle_mic() {
            Ok(true) => Ok(()),
            Ok(false) => Err(ActionError::new("not found")),
            Err(_) => Err(ActionError::new("failed")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_knows_punctuation_and_not_nonsense() {
        let r = WindowsShortcuts;
        assert!(r.vk_for_char('-').is_some());
        assert!(
            r.vk_for_char('\u{10FFFF}').is_none(),
            "outside the BMP: no key"
        );
    }

    #[test]
    fn a_combo_becomes_down_events_then_up_events_in_reverse() {
        let inputs = build_inputs(&[0x11, 0x25]); // ctrl, left (an extended key)
        assert_eq!(inputs.len(), 4);
        let shape: Vec<(u16, u32)> = inputs
            .iter()
            .map(|i| {
                assert_eq!(i.r#type, INPUT_KEYBOARD);
                // SAFETY: every INPUT built above is a keyboard one.
                let ki = unsafe { i.Anonymous.ki };
                (ki.wVk.0, ki.dwFlags.0)
            })
            .collect();
        let (up, ext) = (KEYEVENTF_KEYUP.0, KEYEVENTF_EXTENDEDKEY.0);
        assert_eq!(
            shape,
            [(0x11, 0), (0x25, ext), (0x25, ext | up), (0x11, up)]
        );
    }

    #[test]
    fn a_partial_send_releases_every_key_of_the_combo() {
        let inputs = build_inputs(&[0x11, 0x10, 0x4D]); // ctrl, shift, m
        let ups = key_up_half(&inputs);
        let shape: Vec<(u16, bool)> = ups
            .iter()
            .map(|i| {
                // SAFETY: every INPUT built above is a keyboard one.
                let ki = unsafe { i.Anonymous.ki };
                (ki.wVk.0, ki.dwFlags.0 & KEYEVENTF_KEYUP.0 != 0)
            })
            .collect();
        assert_eq!(shape, [(0x4D, true), (0x10, true), (0x11, true)]);
        assert!(key_up_half(&[]).is_empty());
    }

    #[test]
    fn programs_resolve_to_a_file_and_never_by_prefix() {
        assert!(
            resolve_program("cmd").is_some(),
            "found in the system folder"
        );
        assert!(resolve_program("notepad.exe").is_some());
        assert!(resolve_program("bureau-no-such-program-7f3a").is_none());
        assert!(resolve_program(r"C:\bureau-test-no-such-folder-7f3a\x.exe").is_none());
        assert!(
            resolve_program(r"C:\Windows").is_none(),
            "a folder is not a program"
        );
    }

    /// Starts nothing: refused before anything is looked up, even where `D:\Dev` could exist.
    #[test]
    fn an_unquoted_path_with_a_space_is_refused() {
        assert_eq!(
            WindowsShortcuts.run_command(r"C:\Program Files\bureau-test-no-such\x.exe --a"),
            Err(ActionError::new("not configured"))
        );
    }

    /// Starts nothing: an existing file that is not an `.exe` or `.com` is refused (`cmd.exe`
    /// would run it, and read `&` and `%VAR%` in the line).
    #[test]
    fn a_batch_file_is_refused_and_nothing_starts() {
        let dir = std::env::temp_dir().join(format!("bureau-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["x.bat", "x.cmd"] {
            let file = dir.join(name);
            std::fs::write(&file, "@echo off\r\n").unwrap();
            let line = format!("\"{}\" & echo hi", file.display());
            assert_eq!(
                WindowsShortcuts.run_command(&line),
                Err(ActionError::new("not supported")),
                "{name}"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Starts nothing: `x.bat:y.exe` names a stream and ends in `.exe`; it is refused as one.
    #[test]
    fn an_alternate_data_stream_is_refused_and_nothing_starts() {
        let dir = std::env::temp_dir().join(format!("bureau-ads-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let host = dir.join("x.bat");
        std::fs::write(&host, "@echo off\r\n").unwrap();
        let stream = format!("{}:y.exe", host.display());
        assert!(
            std::fs::write(&stream, "not a program").is_ok(),
            "NTFS stream"
        );
        let line = format!("\"{stream}\" --x");
        assert_eq!(
            WindowsShortcuts.run_command(&line),
            Err(ActionError::new("not supported"))
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Starts nothing: an absolute `app` path that is not a program, a `.lnk` or a folder.
    #[test]
    fn an_app_path_to_a_batch_file_is_refused_before_the_shell() {
        for app in [
            r"C:\bureau-test-no-such\x.bat",
            r"C:\bureau-test-no-such\x.cmd",
        ] {
            assert_eq!(
                WindowsShortcuts.open_app(app),
                Err(ActionError::new("not supported")),
                "{app}"
            );
        }
    }

    #[test]
    fn relative_names_with_a_folder_are_not_looked_up() {
        assert!(resolve_program(r"tools\cmd.exe").is_none());
        assert!(resolve_program("./cmd.exe").is_none());
        assert!(resolve_program("C:cmd.exe").is_none());
    }

    #[test]
    fn the_working_folder_for_a_shell_target_is_never_the_current_one() {
        let sys = String::from_utf16_lossy(&wide(&system_dir().unwrap())[..]);
        let dir = |t: &str| String::from_utf16_lossy(&shell_directory(t));
        assert_eq!(
            dir("notepad").trim_end_matches('\0'),
            sys.trim_end_matches('\0')
        );
        assert_eq!(
            dir("https://example.com/").trim_end_matches('\0'),
            sys.trim_end_matches('\0')
        );
        assert_eq!(
            dir(r"C:\Windows\notepad.exe").trim_end_matches('\0'),
            r"C:\Windows"
        );
    }

    /// Flags passed, not a launch: a command never shares our console (no inherit, no visible
    /// console of its own) and keeps its Unicode environment.
    #[test]
    fn a_command_gets_its_own_hidden_console_and_a_unicode_environment() {
        use windows::Win32::System::Threading::DETACHED_PROCESS;
        let f = command_creation_flags().0;
        assert_ne!(f & CREATE_NO_WINDOW.0, 0);
        assert_ne!(f & CREATE_UNICODE_ENVIRONMENT.0, 0);
        assert_eq!(
            f & DETACHED_PROCESS.0,
            0,
            "mutually exclusive with NO_WINDOW"
        );
    }

    /// Starts `whoami.exe` (prints a name, changes nothing) by its absolute path.
    #[test]
    fn a_console_program_starts_through_the_command_path() {
        let line = format!("\"{}\\whoami.exe\"", system_dir().unwrap());
        assert_eq!(WindowsShortcuts.run_command(&line), Ok(()));
    }

    #[test]
    fn win32_errors_map_to_the_boards_reasons() {
        assert_eq!(reason_for(2), ActionError::new("not found"));
        assert_eq!(reason_for(3), ActionError::new("not found"));
        assert_eq!(reason_for(0x8007_0002), ActionError::new("not found"));
        assert_eq!(reason_for(0x8007_0003), ActionError::new("not found"));
        assert_eq!(reason_for(5), ActionError::new("failed"));
        assert_eq!(reason_for(0x8007_0005), ActionError::new("failed"));
        assert_eq!(reason_for(0x8000_4005), ActionError::new("failed"));
    }

    #[test]
    fn the_wide_line_is_nul_terminated_and_unchanged() {
        let w = wide("a & b | c");
        assert_eq!(w.last(), Some(&0));
        assert_eq!(String::from_utf16(&w[..w.len() - 1]).unwrap(), "a & b | c");
    }

    /// Reads a BSTR VARIANT back (the `windows` crate's own conversion needs another feature).
    fn bstr_text(v: &VARIANT) -> String {
        use windows::Win32::System::Variant::VT_BSTR;
        assert_eq!(v.vt(), VT_BSTR);
        // SAFETY: vt says the union holds a BSTR.
        unsafe { String::from_utf16_lossy(&v.Anonymous.Anonymous.Anonymous.bstrVal) }
    }

    /// Builds the arguments only: nothing is started.
    #[test]
    fn explorer_gets_the_target_whole_and_the_open_verb() {
        use windows::Win32::System::Variant::VT_I4;
        let dir = wide(r"C:\Program Files\X");
        let c = shell_execute_call(r"C:\Program Files\X\x.exe", None, &dir);
        assert_eq!(
            String::from_utf16_lossy(&c.file),
            r"C:\Program Files\X\x.exe"
        );
        assert!(c.args.is_empty(), "no arguments: an empty VARIANT");
        assert_eq!(bstr_text(&c.dir), r"C:\Program Files\X", "no trailing NUL");
        assert_eq!(bstr_text(&c.operation), "open");
        assert_eq!(c.show.vt(), VT_I4);
        // SAFETY: vt says the union holds an i32.
        assert_eq!(unsafe { c.show.Anonymous.Anonymous.Anonymous.lVal }, 1);
    }

    #[test]
    fn a_target_with_shell_characters_stays_one_string_and_arguments_stay_apart() {
        let c = shell_execute_call("a & b | %PATH% \u{e9}", Some("--x \"y\""), &wide("C:\\"));
        assert_eq!(String::from_utf16_lossy(&c.file), "a & b | %PATH% \u{e9}");
        assert_eq!(bstr_text(&c.args), "--x \"y\"");
        assert_eq!(bstr_text(&c.dir), "C:\\");
    }

    /// The one test that starts something through the real Explorer path: `winver.exe` (an
    /// About box that changes nothing), found by a process snapshot, whose parent must be the
    /// process that owns the desktop's shell window, `explorer.exe`; then ended. Run it by hand:
    /// `bureau-providers-bureau_providers.exe --ignored explorer_starts`.
    #[test]
    #[ignore = "starts winver.exe on this PC"]
    fn explorer_starts_a_program_that_is_not_our_child() {
        use std::collections::HashMap;
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        };
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
        use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

        // pid -> (parent pid, exe name)
        fn processes() -> HashMap<u32, (u32, String)> {
            let mut all = HashMap::new();
            // SAFETY: a snapshot handle closed below, and a correctly sized entry.
            unsafe {
                let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
                let mut e = PROCESSENTRY32W {
                    dwSize: size_of::<PROCESSENTRY32W>() as u32,
                    ..Default::default()
                };
                let mut more = Process32FirstW(snap, &mut e).is_ok();
                while more {
                    let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
                    all.insert(
                        e.th32ProcessID,
                        (
                            e.th32ParentProcessID,
                            String::from_utf16_lossy(&e.szExeFile[..n]),
                        ),
                    );
                    more = Process32NextW(snap, &mut e).is_ok();
                }
                let _ = CloseHandle(snap);
            }
            all
        }

        let before = processes();
        let target = format!(r"{}\winver.exe", system_dir().unwrap());
        let dir = shell_directory(&target);
        std::thread::spawn(move || {
            // SAFETY: balanced just below.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
                .ok()
                .unwrap();
            let r = explorer_open(&target, None, &dir);
            // SAFETY: pairs the call above.
            unsafe { CoUninitialize() };
            r
        })
        .join()
        .unwrap()
        .expect("Explorer's ShellExecute returned an error");

        let mut started = None;
        for _ in 0..50 {
            started = processes().into_iter().find(|(pid, (_, name))| {
                name.eq_ignore_ascii_case("winver.exe") && !before.contains_key(pid)
            });
            if started.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let (pid, (parent, _)) = started.expect("winver.exe did not appear within 5 s");

        let mut shell_pid = 0u32;
        // SAFETY: plain queries.
        unsafe { GetWindowThreadProcessId(GetShellWindow(), Some(&mut shell_pid)) };
        // End it before any assertion can fail.
        // SAFETY: a handle opened and closed here, for a process we just saw start.
        unsafe {
            if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                let _ = TerminateProcess(h, 0);
                let _ = CloseHandle(h);
            }
        }
        assert_ne!(shell_pid, 0, "no shell window");
        assert_ne!(parent, std::process::id(), "winver is our child");
        assert_eq!(
            parent, shell_pid,
            "winver's parent is not the shell's process"
        );
    }

    /// Starts nothing: the program is in a folder that does not exist.
    #[test]
    fn a_missing_program_is_not_found_and_nothing_starts() {
        let line = r#""C:\bureau-test-no-such-folder-7f3a\nothing.exe" --x"#;
        assert_eq!(
            WindowsShortcuts.run_command(line),
            Err(ActionError::new("not found"))
        );
    }
}
