//! The computer's output volume through Windows Core Audio: the default render endpoint's
//! master volume and mute (`IAudioEndpointVolume`). No device, or any failure: nothing is
//! reported, so the board hides the slider rather than showing 0.

use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    EDataFlow, ERole, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eCommunications, eConsole,
    eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::GUID;

use crate::mic::{Mic, Microphones, NotSet};

/// Master volume scalar (0.0-1.0) to a whole percent; muted reads as 0, as PROTOCOL.md says.
/// NaN counts as 0.
pub(super) fn scalar_to_percent(scalar: f32, muted: bool) -> i64 {
    if muted || scalar.is_nan() {
        return 0;
    }
    (f64::from(scalar.clamp(0.0, 1.0)) * 100.0).round() as i64
}

/// A percent from the board to a scalar, clamped to 0-100.
pub(super) fn percent_to_scalar(percent: u32) -> f32 {
    percent.min(100) as f32 / 100.0
}

/// COM for this thread, once. A thread already in another apartment is fine: COM is usable
/// either way.
fn ensure_com() {
    thread_local! { static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    DONE.with(|d| {
        if !d.get() {
            // SAFETY: plain apartment init; "already initialised" results are fine.
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr.is_err() {
                tracing::debug!("CoInitializeEx: {hr:?}");
            }
            d.set(true);
        }
    });
}

/// The default output's volume.
fn endpoint() -> windows::core::Result<IAudioEndpointVolume> {
    default_endpoint(eRender, eMultimedia)
}

/// The volume control of a default device, asked for every time (the person may change the output). The
/// enumerator is kept for the thread: the media poller comes here every second, and only a call
/// that failed is a reason to make another.
fn default_endpoint(flow: EDataFlow, role: ERole) -> windows::core::Result<IAudioEndpointVolume> {
    thread_local! {
        static DEVICES: std::cell::RefCell<Option<IMMDeviceEnumerator>> =
            const { std::cell::RefCell::new(None) };
    }
    ensure_com();
    let kept = DEVICES.take();
    // SAFETY: COM calls on interfaces we own; the out pointers are filled by the callee.
    unsafe {
        let devices: IMMDeviceEnumerator = match kept {
            Some(d) => d,
            None => CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?,
        };
        let device = devices.GetDefaultAudioEndpoint(flow, role)?;
        let volume = device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)?;
        DEVICES.set(Some(devices));
        Ok(volume)
    }
}

/// The volume as a percent (0 while muted), or None when there is no default output device.
pub(super) fn read() -> Option<i64> {
    let read = || -> windows::core::Result<i64> {
        let ep = endpoint()?;
        // SAFETY: both calls only return a value.
        let (scalar, muted) = unsafe { (ep.GetMasterVolumeLevelScalar()?, ep.GetMute()?) };
        Ok(scalar_to_percent(scalar, muted.as_bool()))
    };
    read()
        .inspect_err(|e| tracing::debug!("volume read failed: {e}"))
        .ok()
}

/// Set the master volume, 0-100. Raising it also unmutes (the slider is the person's intent);
/// 0 leaves the mute as it is.
pub(super) fn set(percent: u32) -> windows::core::Result<()> {
    let ep = endpoint()?;
    // SAFETY: the event context is a zero GUID (none); the scalar is within 0.0-1.0.
    unsafe {
        ep.SetMasterVolumeLevelScalar(percent_to_scalar(percent), &GUID::zeroed())?;
        if percent > 0 && ep.GetMute()?.as_bool() {
            ep.SetMute(false, &GUID::zeroed())?;
        }
    }
    Ok(())
}

/// The default microphones: the one programs record from and the one calls use (often the same).
/// None for one that is there but would not open; one there isn't (ERROR_NOT_FOUND) is left out.
fn microphones() -> Vec<Option<IAudioEndpointVolume>> {
    [eConsole, eCommunications]
        .into_iter()
        .filter_map(|role| match default_endpoint(eCapture, role) {
            Ok(mic) => Some(Some(mic)),
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => None,
            Err(e) => {
                tracing::debug!("a default microphone would not open: {e}");
                Some(None)
            }
        })
        .collect()
}

/// Windows' default microphones for the rules of `mic.rs`: it only reads and sets each.
pub struct WindowsMics;

/// None: it would not open, so it can't say and can't be set.
struct Endpoint(Option<IAudioEndpointVolume>);

impl Mic for Endpoint {
    fn muted(&self) -> Option<bool> {
        // SAFETY: the call only returns a value.
        unsafe { self.0.as_ref()?.GetMute() }
            .ok()
            .map(|m| m.as_bool())
    }

    fn set_muted(&self, muted: bool) -> Result<(), NotSet> {
        let mic = self.0.as_ref().ok_or(NotSet)?;
        // SAFETY: the event context is a zero GUID (none).
        unsafe { mic.SetMute(muted, &GUID::zeroed()) }.map_err(|_| NotSet)
    }
}

impl Microphones for WindowsMics {
    fn defaults(&self) -> Vec<Box<dyn Mic>> {
        microphones()
            .into_iter()
            .map(|e| Box::new(Endpoint(e)) as Box<dyn Mic>)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_rounds_and_clamps() {
        assert_eq!(scalar_to_percent(0.0, false), 0);
        assert_eq!(scalar_to_percent(1.0, false), 100);
        assert_eq!(scalar_to_percent(0.504, false), 50);
        assert_eq!(scalar_to_percent(0.506, false), 51);
        assert_eq!(scalar_to_percent(0.37, false), 37);
        assert_eq!(scalar_to_percent(1.7, false), 100);
        assert_eq!(scalar_to_percent(-0.2, false), 0);
        assert_eq!(scalar_to_percent(f32::NAN, false), 0);
        assert_eq!(scalar_to_percent(f32::INFINITY, false), 100);
    }

    #[test]
    fn muted_reads_zero() {
        assert_eq!(scalar_to_percent(0.8, true), 0);
    }

    #[test]
    fn percent_converts_and_clamps() {
        assert_eq!(percent_to_scalar(0), 0.0);
        assert_eq!(percent_to_scalar(100), 1.0);
        assert_eq!(percent_to_scalar(40), 0.4);
        assert_eq!(percent_to_scalar(250), 1.0);
    }

    #[test]
    fn percent_round_trips() {
        for p in 0..=100u32 {
            assert_eq!(scalar_to_percent(percent_to_scalar(p), false), i64::from(p));
        }
    }

    /// Reads the real microphones; never changes them. None on a computer without one.
    #[test]
    #[ignore = "needs a Windows session"]
    fn real_mic_reads_its_mute() {
        let muted = crate::mic::muted(&WindowsMics);
        println!("microphones: {}, muted: {muted:?}", microphones().len());
        assert_eq!(muted.is_some(), !microphones().is_empty());
    }

    /// Reads the real default output (needs a Windows session with an output device):
    /// `cargo test -- --ignored --nocapture real_volume`. Never changes anything.
    #[test]
    #[ignore = "needs a real audio output"]
    fn real_volume_reads_a_percent() {
        let v = read();
        println!("system volume: {v:?}");
        assert!(v.is_some_and(|p| (0..=100).contains(&p)));
    }
}
