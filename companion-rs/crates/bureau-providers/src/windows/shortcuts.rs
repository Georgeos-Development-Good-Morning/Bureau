//! Shortcuts through the Windows API. No `cmd.exe`, no keyboard hook: `SendInput` for keys,
//! `ShellExecuteExW` for an app or URL, `CreateProcessW` for a command line.
//!
//! The tests here only build arguments and map errors, or start nothing (a program that does
//! not exist): none of them locks the screen, types, or opens anything.

use std::mem::size_of;

use bureau_core::actions::ActionError;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VkKeyScanW,
};
use windows::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, PWSTR, w};

use crate::keys::key_events;
use crate::shortcut::ShortcutRunner;

pub struct WindowsShortcuts;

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

/// `ShellExecuteExW` with "open": a path, a registered name ("notepad"), a URL, or a scheme
/// ("spotify:", "ms-settings:"). `SEE_MASK_FLAG_NO_UI` keeps Windows from popping its own error
/// box. The target is one string handed to the shell API, never to a command interpreter.
fn shell_open(target: &str) -> Result<(), ActionError> {
    let file = wide(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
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

/// `CreateProcessW` on the line, whole: no `cmd.exe`, nothing re-parses `&` or `|`. The program
/// is the line's first word, found as Windows finds it. We don't wait for the process.
fn create_process(line: &str) -> Result<(), ActionError> {
    let mut command = wide(line); // CreateProcessW may write into this buffer
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: a mutable NUL-terminated line, initialised structs, handles closed below.
    let started = unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NEW_PROCESS_GROUP,
            None,
            PCWSTR::null(),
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

impl ShortcutRunner for WindowsShortcuts {
    fn vk_for_char(&self, c: char) -> Option<u8> {
        let mut units = [0u16; 2];
        if c.encode_utf16(&mut units).len() != 1 {
            return None;
        }
        // SAFETY: plain lookup in the current keyboard layout.
        let scanned = unsafe { VkKeyScanW(units[0]) };
        (scanned != -1 && (scanned & 0xFF) != 0xFF).then_some((scanned & 0xFF) as u8)
    }

    fn send_keys(&self, vks: &[u8]) -> Result<(), ActionError> {
        let inputs = build_inputs(vks);
        // SAFETY: a slice of fully initialised INPUTs and their real size.
        let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        if sent as usize == inputs.len() {
            Ok(())
        } else {
            Err(ActionError::new("permission denied"))
        }
    }

    fn open_url(&self, url: &str) -> Result<(), ActionError> {
        shell_open(url)
    }

    fn open_app(&self, app: &str) -> Result<(), ActionError> {
        shell_open(app)
    }

    fn run_command(&self, line: &str) -> Result<(), ActionError> {
        create_process(line)
    }

    fn lock(&self) -> Result<(), ActionError> {
        // SAFETY: no arguments.
        unsafe { LockWorkStation() }.map_err(|_| ActionError::new("permission denied"))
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
