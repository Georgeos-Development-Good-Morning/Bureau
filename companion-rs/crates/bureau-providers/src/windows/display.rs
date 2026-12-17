//! Whether this PC's monitor is on, as Windows says it (`GUID_CONSOLE_DISPLAY_STATE`): the power
//! manager calls back on every change, and once with the present state when asked to. No window, no
//! thread of ours.

use std::ffi::c_void;
use std::sync::Once;
use std::sync::atomic::{AtomicU8, Ordering};

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows::Win32::System::Power::{
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING, PowerSettingRegisterNotification,
};
use windows::Win32::UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_POWERSETTINGCHANGE};
use windows::core::GUID;

use crate::display::{Display, is_on};

const GUID_CONSOLE_DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);

const UNKNOWN: u8 = 0;
const OFF: u8 = 1;
const ON: u8 = 2;
static STATE: AtomicU8 = AtomicU8::new(UNKNOWN);

/// Called by the power manager, on a thread of its own.
unsafe extern "system" fn changed(_: *const c_void, kind: u32, setting: *const c_void) -> u32 {
    if kind == PBT_POWERSETTINGCHANGE && !setting.is_null() {
        // SAFETY: for PBT_POWERSETTINGCHANGE `setting` is a POWERBROADCAST_SETTING, valid for
        // the call; its `Data` is a DWORD for this setting, checked by `DataLength`.
        let value = unsafe {
            let s = setting.cast::<POWERBROADCAST_SETTING>();
            let data = std::ptr::addr_of!((*s).Data).cast::<u32>();
            ((*s).PowerSetting == GUID_CONSOLE_DISPLAY_STATE && (*s).DataLength >= 4)
                .then(|| data.read_unaligned())
        };
        if let Some(on) = value.and_then(is_on) {
            STATE.store(if on { ON } else { OFF }, Ordering::Release);
        }
    }
    ERROR_SUCCESS.0
}

/// Asks to be told, once for the life of the process (so it is never unregistered).
fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let how = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(changed),
            Context: std::ptr::null_mut(),
        };
        let mut registration = std::ptr::null_mut();
        // SAFETY: with DEVICE_NOTIFY_CALLBACK the recipient is a pointer to the parameters, which
        // are copied during the call; the callback is a plain function that lives for ever.
        let result = unsafe {
            PowerSettingRegisterNotification(
                &GUID_CONSOLE_DISPLAY_STATE,
                DEVICE_NOTIFY_CALLBACK,
                HANDLE((&raw const how).cast_mut().cast()),
                &mut registration,
            )
        };
        if result != ERROR_SUCCESS {
            tracing::warn!(
                "Windows won't say when the monitor turns off ({})",
                result.0
            );
        }
    });
}

pub struct WindowsDisplay;

impl Display for WindowsDisplay {
    fn on(&self) -> Option<bool> {
        register();
        match STATE.load(Ordering::Acquire) {
            OFF => Some(false),
            ON => Some(true),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows says the present state by itself: `cargo test -- --ignored --nocapture real_monitor`.
    #[test]
    #[ignore = "needs a Windows session with a monitor"]
    fn real_monitor_says_its_state() {
        let display = WindowsDisplay;
        for _ in 0..50 {
            if display.on().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        println!("monitor on: {:?}", display.on());
        assert!(display.on().is_some());
    }
}
