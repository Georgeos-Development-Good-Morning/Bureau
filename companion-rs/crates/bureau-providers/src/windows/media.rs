//! System-wide now playing through Windows' media session API: Spotify, browsers, the Media
//! Player app, anything in the volume flyout. Seeking works only where the session says it
//! takes a new position. Volume is the default output's master volume through Core Audio
//! (`volume.rs`); with no output device, `can_volume` is not sent.

use std::sync::{Mutex, OnceLock};

use bureau_core::actions::{ActionError, MediaCommand};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

use super::volume;
use crate::media::{MediaProvider, NowPlaying, app_name};

const TICKS_PER_S: i64 = 10_000_000; // WinRT TimeSpan: 100 ns

/// Every thread that calls WinRT joins the multithreaded apartment once, and the process keeps
/// an MTA alive (`CoIncrementMTAUsage`, once) so a thread that was put in a single-threaded
/// apartment by someone else can still call WinRT.
fn ensure_apartment() {
    static MTA: OnceLock<()> = OnceLock::new();
    thread_local! { static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    DONE.with(|d| {
        if !d.get() {
            // SAFETY: plain apartment init; "already initialised" results are fine.
            if let Err(e) = unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
                if e.code() == RPC_E_CHANGED_MODE {
                    tracing::debug!("this thread is already in a single-threaded apartment");
                } else {
                    tracing::debug!("RoInitialize: {e}");
                }
            }
            d.set(true);
        }
    });
    MTA.get_or_init(|| {
        // SAFETY: no arguments; the cookie is kept for the life of the process, on purpose.
        if let Err(e) = unsafe { CoIncrementMTAUsage() } {
            tracing::debug!("CoIncrementMTAUsage: {e}");
        }
    });
}

pub struct WindowsMedia {
    manager: Mutex<Option<Manager>>,
}

impl Default for WindowsMedia {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsMedia {
    pub fn new() -> Self {
        Self {
            manager: Mutex::new(None),
        }
    }

    /// The lock is only held to read or write the cached manager, never across a WinRT call
    /// that can wait (the action workers and the feed's reads share it), and a poisoned lock is
    /// recovered. When the manager can't give a session because its service went away
    /// (`manager_is_gone`: Explorer restarted) it is dropped, so the next call asks for a fresh
    /// one; when nothing is playing it is kept, as asking for a new one every poll is costly.
    fn session(&self) -> Option<Session> {
        ensure_apartment();
        let cached = self
            .manager
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let manager = match cached {
            Some(m) => m,
            None => {
                let m = Manager::RequestAsync().ok()?.join().ok()?;
                *self.manager.lock().unwrap_or_else(|e| e.into_inner()) = Some(m.clone());
                m
            }
        };
        match manager.GetCurrentSession() {
            Ok(s) => Some(s),
            Err(e) => {
                if manager_is_gone(e.code().0) {
                    *self.manager.lock().unwrap_or_else(|e| e.into_inner()) = None;
                }
                None
            }
        }
    }
}

/// An error that means the media service behind the cached manager is gone (RPC disconnected,
/// server died or unavailable, call failed), not merely "no session right now" (which comes
/// back as an empty result with no failure code of these kinds).
fn manager_is_gone(hresult: i32) -> bool {
    matches!(
        hresult as u32,
        0x8001_0108 // RPC_E_DISCONNECTED
        | 0x8001_0007 // RPC_E_SERVER_DIED
        | 0x8001_0012 // RPC_E_SERVER_DIED_DNE
        | 0x8001_0105 // RPC_E_SERVERFAULT
        | 0x8007_06BA // RPC_S_SERVER_UNAVAILABLE
        | 0x8007_06BE // RPC_S_CALL_FAILED
        | 0x8007_06BF // RPC_S_CALL_FAILED_DNE
    )
}

fn seconds(ticks: i64) -> i64 {
    ticks / TICKS_PER_S // truncates toward zero, as `int(total_seconds())` does
}

impl MediaProvider for WindowsMedia {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["media"]
    }

    fn now_playing(&self) -> NowPlaying {
        // The computer's volume is known with or without a track.
        let volume = volume::read();
        let sound = |mut np: NowPlaying| {
            np.can_volume = volume.map(|_| true);
            np.volume = volume;
            np
        };
        let Some(s) = self.session() else {
            return sound(NowPlaying::default());
        };
        let read = || -> windows::core::Result<NowPlaying> {
            let props = s.TryGetMediaPropertiesAsync()?.join()?;
            let info = s.GetPlaybackInfo()?;
            let timeline = s.GetTimelineProperties()?;
            let text = |h: windows::core::Result<windows::core::HSTRING>| {
                h.ok()
                    .map(|h| h.to_string_lossy())
                    .filter(|t| !t.is_empty())
            };
            let duration = seconds(timeline.EndTime()?.duration);
            Ok(NowPlaying {
                playing: info.PlaybackStatus()? == Status::Playing,
                title: text(props.Title()),
                artist: text(props.Artist()),
                app: s
                    .SourceAppUserModelId()
                    .ok()
                    .and_then(|h| app_name(&h.to_string_lossy())),
                album: text(props.AlbumTitle()),
                position_s: Some(seconds(timeline.Position()?.duration)),
                duration_s: (duration > 0).then_some(duration),
                can_seek: Some(
                    info.Controls()
                        .and_then(|c| c.IsPlaybackPositionEnabled())
                        .unwrap_or(false),
                ),
                ..NowPlaying::default()
            })
        };
        sound(read().unwrap_or_else(|e| {
            tracing::debug!("media read failed: {e}");
            NowPlaying::default()
        }))
    }

    fn set_volume(&self, percent: u32) -> Result<(), ActionError> {
        volume::set(percent).map_err(|e| {
            tracing::debug!("volume set failed: {e}");
            ActionError::new("volume unavailable")
        })
    }

    fn control(&self, command: MediaCommand) -> Result<(), ActionError> {
        let s = self.session().ok_or(ActionError::new("no player"))?;
        let taken = match command {
            MediaCommand::PlayPause => s.TryTogglePlayPauseAsync(),
            MediaCommand::Next => s.TrySkipNextAsync(),
            MediaCommand::Prev => s.TrySkipPreviousAsync(),
        }
        .and_then(|a| a.join())
        .map_err(|_| ActionError::new("player refused"))?;
        if taken {
            Ok(())
        } else {
            Err(ActionError::new("player refused"))
        }
    }

    fn seek(&self, to: u32) -> Result<(), ActionError> {
        let s = self.session().ok_or(ActionError::new("no player"))?;
        let can = s
            .GetPlaybackInfo()
            .and_then(|i| i.Controls())
            .and_then(|c| c.IsPlaybackPositionEnabled())
            .unwrap_or(false);
        if !can {
            return Err(ActionError::new("not supported"));
        }
        // Positions are on the session's timeline, which may not start at 0.
        let start = s
            .GetTimelineProperties()
            .and_then(|t| t.StartTime())
            .map_or(0, |t| t.duration);
        let ticks = seek_ticks(start, to).ok_or(ActionError::new("out of range"))?;
        match s
            .TryChangePlaybackPositionAsync(ticks)
            .and_then(|a| a.join())
        {
            Ok(true) => Ok(()),
            _ => Err(ActionError::new("player refused")),
        }
    }

    /// Windows hands the cover over as a stream; copy it into memory.
    fn artwork(&self) -> Option<Vec<u8>> {
        let s = self.session()?;
        let props = s.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
        let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
        let size = stream.Size().ok()?;
        if size == 0 || size > bureau_core::art::MAX_COVER_BYTES as u64 {
            return None; // the app says how big; don't allocate whatever it says
        }
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
        // Size the buffer from what was really loaded, not from what the stream said.
        let loaded = reader.LoadAsync(size as u32).ok()?.join().ok()? as usize;
        if loaded == 0 || loaded > size as usize {
            return None;
        }
        let mut bytes = vec![0u8; loaded];
        reader.ReadBytes(&mut bytes).ok()?;
        Some(bytes)
    }
}

/// The timeline position in 100 ns ticks, or None when it does not fit (a timeline start
/// the app reports near `i64::MAX` must not wrap into a negative position).
fn seek_ticks(start: i64, seconds: u32) -> Option<i64> {
    i64::from(seconds)
        .checked_mul(TICKS_PER_S)
        .and_then(|t| start.checked_add(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seek_ticks_refuse_overflow() {
        assert_eq!(seek_ticks(0, 1), Some(TICKS_PER_S));
        assert_eq!(seek_ticks(5, 0), Some(5));
        assert_eq!(seek_ticks(i64::MAX - 1, 1), None);
        assert_eq!(seek_ticks(i64::MAX, 0), Some(i64::MAX));
        assert!(seek_ticks(0, 999_999).is_some());
    }

    #[test]
    fn only_a_dead_service_drops_the_cached_manager() {
        use windows::Win32::Foundation::{RPC_E_DISCONNECTED, S_OK};
        assert!(manager_is_gone(RPC_E_DISCONNECTED.0));
        assert!(
            manager_is_gone(0x8007_06BAu32 as i32),
            "RPC_S_SERVER_UNAVAILABLE"
        );
        assert!(
            !manager_is_gone(S_OK.0),
            "an empty result: nothing is playing"
        );
        assert!(!manager_is_gone(0x8000_4003u32 as i32), "E_POINTER");
        assert!(!manager_is_gone(0x8007_0005u32 as i32), "access denied");
    }

    #[test]
    fn reads_without_a_session_gracefully_and_refuses_commands_with_no_player() {
        let m = WindowsMedia::new();
        assert_eq!(m.capabilities(), vec!["media"]);
        let np = m.now_playing(); // whatever this PC is playing, or nothing
        eprintln!("now playing: {np:?}");
        assert!(
            np.title.as_deref() != Some(""),
            "an empty title is None, not \"\""
        );
        if np.title.is_none() && !np.playing {
            assert_eq!(
                m.control(MediaCommand::Next),
                Err(ActionError::new("no player"))
            );
        }
    }
}
