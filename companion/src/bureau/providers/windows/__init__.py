"""Windows providers."""

from __future__ import annotations

import ctypes
import logging
import os
import subprocess

from ..base import MediaProvider, NowPlaying
from ..common.shortcuts import BaseShortcutRunner

log = logging.getLogger(__name__)

CMD_METACHARS = set('&|<>^%"\r\n')


class WindowsShortcuts(BaseShortcutRunner):
    is_windows = True

    def open_app(self, target: str) -> None:
        # Accepts a full path, a registered app name ("notepad"), or a URI
        # scheme ("spotify:", "ms-settings:").
        try:
            os.startfile(target)  # type: ignore[attr-defined]
        except OSError:
            # cmd.exe re-parses its whole command line even with shell=False, so `&`, `|`
            # and friends in the target would run extra commands. The target comes from
            # the local config, but refuse rather than rely on that.
            if any(c in target for c in CMD_METACHARS):
                log.warning("app target contains characters cmd.exe would interpret; not starting it")
                return
            subprocess.Popen(["cmd", "/c", "start", "", target], shell=False)

    def lock(self) -> None:
        ctypes.windll.user32.LockWorkStation()  # type: ignore[attr-defined]


class WindowsMedia(MediaProvider):
    """System-wide now playing through Windows' media session API.

    Covers Spotify, browsers, the Media Player app, and anything else that
    shows up in the Windows volume flyout. Needs the `windows-media` extra.
    """

    def __init__(self) -> None:
        try:
            from winrt.windows.media.control import (
                GlobalSystemMediaTransportControlsSessionManager as Manager,
                GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
            )
        except Exception:
            self._manager_cls = None
            return
        self._manager_cls = Manager
        self._status = Status
        self._manager = None

    @property
    def capabilities(self) -> set[str]:
        return {"media"} if self._manager_cls else set()

    async def _session(self):
        if self._manager is None:
            self._manager = await self._manager_cls.request_async()
        return self._manager.get_current_session()

    async def now_playing(self) -> NowPlaying:
        if not self._manager_cls:
            return NowPlaying(playing=False)
        try:
            s = await self._session()
            if s is None:
                return NowPlaying(playing=False)
            props = await s.try_get_media_properties_async()
            info = s.get_playback_info()
            tl = s.get_timeline_properties()
            app = (s.source_app_user_model_id or "").split("!")[0].removesuffix(".exe")
            return NowPlaying(
                playing=info.playback_status == self._status.PLAYING,
                title=props.title or None,
                artist=props.artist or None,
                app=app or None,
                position_s=int(tl.position.total_seconds()) if tl.position else None,
                duration_s=int(tl.end_time.total_seconds()) if tl.end_time else None,
            )
        except Exception as e:
            log.debug("media read failed: %s", e)
            return NowPlaying(playing=False)

    async def artwork(self) -> bytes | None:
        # Windows hands the cover over as a stream; copy it into memory.
        if not self._manager_cls:
            return None
        try:
            from winrt.windows.storage.streams import Buffer, InputStreamOptions

            s = await self._session()
            if s is None:
                return None
            props = await s.try_get_media_properties_async()
            if props.thumbnail is None:
                return None
            stream = await props.thumbnail.open_read_async()
            buf = Buffer(stream.size)
            await stream.read_async(buf, buf.capacity, InputStreamOptions.READ_AHEAD)
            return bytes(memoryview(buf)[: buf.length])
        except Exception as e:
            log.debug("cover read failed: %s", e)
            return None

    async def control(self, command: str) -> None:
        if not self._manager_cls:
            return
        s = await self._session()
        if s is None:
            return
        if command == "play_pause":
            await s.try_toggle_play_pause_async()
        elif command == "next":
            await s.try_skip_next_async()
        elif command == "prev":
            await s.try_skip_previous_async()
