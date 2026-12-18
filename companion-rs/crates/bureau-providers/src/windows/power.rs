//! Efficiency mode (EcoQoS) for this process: Windows runs its threads on the efficient cores at a
//! low clock and says so in Task Manager.
//!
//! NOT called by `bureau run`, on purpose. It saves power, but it makes the figure the resource
//! budget is written in, CPU seconds, worse: measured on the development PC (hybrid CPU, Windows
//! 11), the same start-up work that took 0.4 s of CPU took 2.4 s, because the work runs several
//! times slower on an efficient core and the process is charged for the time it takes. If the
//! budget is ever stated in energy rather than CPU time, call `save_power()` at the start of
//! `bureau run`.

use std::ffi::c_void;

use windows::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    ProcessPowerThrottling, SetProcessInformation,
};

/// Execution-speed throttling on: the bit is both in the mask of what this call controls and
/// in the state it is set to.
fn state() -> PROCESS_POWER_THROTTLING_STATE {
    PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    }
}

/// Turns efficiency mode on for the whole process. A Windows without it (before 10 1709) says no;
/// that is logged once at debug and nothing else changes.
pub fn save_power() -> bool {
    let state = state();
    // SAFETY: the pseudo handle of this process needs no closing; `state` is a valid
    // PROCESS_POWER_THROTTLING_STATE of the size passed, alive for the call.
    let result = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            std::ptr::addr_of!(state).cast::<c_void>(),
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    match result {
        Ok(()) => true,
        Err(e) => {
            tracing::debug!("efficiency mode (EcoQoS) not set: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_execution_speed_throttling_only() {
        let s = state();
        assert_eq!(s.Version, 1);
        assert_eq!(s.ControlMask, 1);
        assert_eq!(s.StateMask, 1);
    }

    #[test]
    fn the_call_is_harmless_on_this_windows() {
        // Whether it is accepted depends on the Windows version; it must not crash either way.
        let _ = save_power();
    }
}
