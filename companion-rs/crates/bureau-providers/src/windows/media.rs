//! System-wide now playing through Windows' media session API: Spotify, browsers, the Media
//! Player app, anything in the volume flyout. Seeking works only where the session says it
//! takes a new position. Volume is the default output's master volume through Core Audio
//! (`volume.rs`); with no output device, `can_volume` is not sent.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use bureau_core::actions::{ActionError, MediaCommand, Repeat};
use windows::Foundation::IAsyncOperation;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Media::MediaPlaybackAutoRepeatMode;
use windows::Storage::Streams::DataReader;
use windows::core::Interface;

use super::{ensure_apartment, volume, wait_until};
use crate::media::{MediaProvider, NowPlaying, app_name};

/// How long the player may take over one question or one command, all its steps together: under
/// the media feed's own limit (6 s), so a player that hangs gives its thread back.
const ANSWER_TIME: Duration = Duration::from_secs(5);
/// The same for a cover (the feed waits 12 s).
const COVER_TIME: Duration = Duration::from_secs(10);
const TICKS_PER_S: i64 = 10_000_000; // WinRT TimeSpan: 100 ns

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
    fn session(&self, deadline: Instant) -> Option<Session> {
        ensure_apartment();
        let cached = self
            .manager
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let manager = match cached {
            Some(m) => m,
            None => {
                let m = wait_until(&Manager::RequestAsync().ok()?, deadline).ok()?;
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

/// Windows' word for what repeats; None for one this program doesn't know.
fn repeat_of(mode: MediaPlaybackAutoRepeatMode) -> Option<Repeat> {
    match mode {
        MediaPlaybackAutoRepeatMode::None => Some(Repeat::Off),
        MediaPlaybackAutoRepeatMode::List => Some(Repeat::All),
        MediaPlaybackAutoRepeatMode::Track => Some(Repeat::One),
        _ => None,
    }
}

impl WindowsMedia {
    /// Asks the current player for a change and waits for its word.
    fn change(
        &self,
        ask: impl FnOnce(&Session) -> windows::core::Result<IAsyncOperation<bool>>,
    ) -> Result<(), ActionError> {
        let deadline = Instant::now() + ANSWER_TIME;
        let s = self
            .session(deadline)
            .ok_or(ActionError::new("no player"))?;
        match ask(&s).and_then(|a| wait_until(&a, deadline)) {
            Ok(true) => Ok(()),
            Ok(false) => Err(ActionError::new("player refused")),
            Err(e) => Err(ActionError::new(refusal(&e))),
        }
    }
}

/// What the board hears when the player didn't take a command.
fn refusal(e: &windows::core::Error) -> &'static str {
    if e.code() == windows::Win32::Foundation::ERROR_TIMEOUT.to_hresult() {
        "timed out"
    } else {
        "player refused"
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
        let deadline = Instant::now() + ANSWER_TIME;
        let Some(s) = self.session(deadline) else {
            return sound(NowPlaying::default());
        };
        let read = || -> windows::core::Result<NowPlaying> {
            let props = wait_until(&s.TryGetMediaPropertiesAsync()?, deadline)?;
            let info = s.GetPlaybackInfo()?;
            let timeline = s.GetTimelineProperties()?;
            let text = |h: windows::core::Result<windows::core::HSTRING>| {
                h.ok()
                    .map(|h| h.to_string_lossy())
                    .filter(|t| !t.is_empty())
            };
            let duration = seconds(timeline.EndTime()?.duration);
            let playing = info.PlaybackStatus()? == Status::Playing;
            let position = timeline.Position()?.duration;
            // None (most players): normal speed.
            let rate = info.PlaybackRate().and_then(|r| r.Value()).unwrap_or(1.0);
            let position = match timeline.LastUpdatedTime() {
                Ok(at) if playing => position_now(
                    position,
                    at.universal_time,
                    ticks_now(),
                    rate,
                    timeline.EndTime()?.duration,
                ),
                _ => position,
            };
            Ok(NowPlaying {
                playing,
                title: text(props.Title()),
                artist: text(props.Artist()),
                app: s
                    .SourceAppUserModelId()
                    .ok()
                    .and_then(|h| app_name(&h.to_string_lossy())),
                album: text(props.AlbumTitle()),
                position_s: Some(seconds(position)),
                duration_s: (duration > 0).then_some(duration),
                can_seek: Some(
                    info.Controls()
                        .and_then(|c| c.IsPlaybackPositionEnabled())
                        .unwrap_or(false),
                ),
                shuffle: info
                    .Controls()
                    .and_then(|c| c.IsShuffleEnabled())
                    .unwrap_or(false)
                    .then(|| info.IsShuffleActive().and_then(|v| v.Value()).ok())
                    .flatten(),
                repeat: info
                    .Controls()
                    .and_then(|c| c.IsRepeatEnabled())
                    .unwrap_or(false)
                    .then(|| info.AutoRepeatMode().and_then(|v| v.Value()).ok())
                    .flatten()
                    .and_then(repeat_of),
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
        self.change(|s| match command {
            MediaCommand::PlayPause => s.TryTogglePlayPauseAsync(),
            MediaCommand::Next => s.TrySkipNextAsync(),
            MediaCommand::Prev => s.TrySkipPreviousAsync(),
        })
    }

    fn set_shuffle(&self, on: bool) -> Result<(), ActionError> {
        self.change(|s| s.TryChangeShuffleActiveAsync(on))
    }

    fn set_repeat(&self, repeat: Repeat) -> Result<(), ActionError> {
        self.change(|s| {
            s.TryChangeAutoRepeatModeAsync(match repeat {
                Repeat::Off => MediaPlaybackAutoRepeatMode::None,
                Repeat::All => MediaPlaybackAutoRepeatMode::List,
                Repeat::One => MediaPlaybackAutoRepeatMode::Track,
            })
        })
    }

    fn seek(&self, to: u32) -> Result<(), ActionError> {
        let deadline = Instant::now() + ANSWER_TIME;
        let s = self
            .session(deadline)
            .ok_or(ActionError::new("no player"))?;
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
            .and_then(|a| wait_until(&a, deadline))
        {
            Ok(true) => Ok(()),
            Err(e) => Err(ActionError::new(refusal(&e))),
            Ok(false) => Err(ActionError::new("player refused")),
        }
    }

    /// Windows hands the cover over as a stream; copy it into memory.
    fn artwork(&self) -> Option<Vec<u8>> {
        let deadline = Instant::now() + COVER_TIME;
        let s = self.session(deadline)?;
        let props = wait_until(&s.TryGetMediaPropertiesAsync().ok()?, deadline).ok()?;
        let open = props.Thumbnail().ok()?.OpenReadAsync().ok()?;
        let stream = wait_until(&open, deadline).ok()?;
        let size = stream.Size().ok()?;
        if size == 0 || size > bureau_core::art::MAX_COVER_BYTES as u64 {
            return None; // the app says how big; don't allocate whatever it says
        }
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
        // Size the buffer from what was really loaded, not from what the stream said.
        let load: IAsyncOperation<u32> = reader.LoadAsync(size as u32).ok()?.cast().ok()?;
        let loaded = wait_until(&load, deadline).ok()? as usize;
        if loaded == 0 || loaded > size as usize {
            return None;
        }
        let mut bytes = vec![0u8; loaded];
        reader.ReadBytes(&mut bytes).ok()?;
        Some(bytes)
    }
}

/// The time as WinRT counts it: 100 ns ticks since 1601.
fn ticks_now() -> i64 {
    const UNIX_EPOCH_S: u64 = 11_644_473_600;
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from((since + Duration::from_secs(UNIX_EPOCH_S)).as_nanos() / 100).unwrap_or(0)
}

/// Where a playing track is now. A player says its position once in a while (a browser only when
/// it starts, stops or is moved) and Windows hands on that old one, with when it was said. `end` is
/// the track's; without one (a live stream) or without a time, the position is left as it is.
fn position_now(position: i64, said_at: i64, now: i64, rate: f64, end: i64) -> i64 {
    if said_at <= 0 || now <= said_at || end <= position || !(rate > 0.0 && rate <= 16.0) {
        return position;
    }
    let gone = (now.saturating_sub(said_at)) as f64 * rate;
    position.saturating_add(gone as i64).min(end)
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
    fn a_playing_position_moves_on_from_when_it_was_said() {
        const S: i64 = TICKS_PER_S;
        let said = 1_000_000 * S;
        let at = |gone: i64, rate: f64| position_now(30 * S, said, said + gone * S, rate, 200 * S);
        assert_eq!(at(0, 1.0), 30 * S);
        assert_eq!(at(45, 1.0), 75 * S);
        assert_eq!(at(10, 2.0), 50 * S);
        assert_eq!(at(3600, 1.0), 200 * S, "never past the end");
        assert_eq!(at(-5, 1.0), 30 * S, "the clock was set back");
        for odd in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(at(45, odd), 30 * S);
        }
        assert_eq!(position_now(30, 0, said, 1.0, 200), 30, "no time given");
        assert_eq!(position_now(30, said, i64::MAX, 1.0, 0), 30, "no end known");
        assert!(ticks_now() > 134_000_000_000_000_000, "after 2025");
    }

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
