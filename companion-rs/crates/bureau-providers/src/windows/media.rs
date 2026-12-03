//! System-wide now playing through Windows' media session API: Spotify, browsers, the Media
//! Player app, anything in the volume flyout. Seeking works only where the session says it
//! takes a new position. Volume is not offered here (Core Audio is another API; Python
//! didn't either), so `can_volume` is never sent.

use std::sync::Mutex;

use bureau_core::actions::{ActionError, MediaCommand};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

use crate::media::{MediaProvider, NowPlaying, app_name};

const TICKS_PER_S: i64 = 10_000_000; // WinRT TimeSpan: 100 ns

/// Every thread that calls WinRT joins the multithreaded apartment once.
fn ensure_apartment() {
    thread_local! { static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    DONE.with(|d| {
        if !d.get() {
            // SAFETY: plain apartment init; "already initialised" results are fine.
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            d.set(true);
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

    fn session(&self) -> Option<Session> {
        ensure_apartment();
        let mut guard = self.manager.lock().ok()?;
        if guard.is_none() {
            *guard = Manager::RequestAsync().ok()?.join().ok();
        }
        guard.as_ref()?.GetCurrentSession().ok()
    }
}

fn seconds(ticks: i64) -> i64 {
    ticks / TICKS_PER_S // truncates toward zero, as `int(total_seconds())` does
}

impl MediaProvider for WindowsMedia {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["media"]
    }

    fn now_playing(&self) -> NowPlaying {
        let Some(s) = self.session() else {
            return NowPlaying::default();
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
        read().unwrap_or_else(|e| {
            tracing::debug!("media read failed: {e}");
            NowPlaying::default()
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
        let ticks = start + i64::from(to) * TICKS_PER_S;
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
        reader.LoadAsync(size as u32).ok()?.join().ok()?;
        let mut bytes = vec![0u8; size as usize];
        reader.ReadBytes(&mut bytes).ok()?;
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
