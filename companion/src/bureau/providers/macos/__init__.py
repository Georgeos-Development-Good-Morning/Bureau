"""macOS providers.

Apple restricts the system-wide "now playing" API for third-party apps, so
media goes through AppleScript and talks to Spotify and Apple Music directly.
The first time it runs, macOS asks permission to control those apps.
"""

from __future__ import annotations

import asyncio
import logging
import subprocess
from pathlib import Path

from ..base import ActionError, MediaProvider, NowPlaying
from ..common.net import http_get
from ..common.shortcuts import BaseShortcutRunner

log = logging.getLogger(__name__)

PLAYERS = ("Spotify", "Music")
SEP = "|~|"

# Checks "is running" first so asking for the track never launches the app.
_NOW_PLAYING = """
if application "{app}" is running then
  tell application "{app}"
    if player state is stopped then return "stopped"
    set t to current track
    set d to duration of t
    if "{app}" is "Spotify" then set d to d / 1000
    return (player state as text) & "{sep}" & (name of t) & "{sep}" & (artist of t) & "{sep}" & (player position as integer) & "{sep}" & (d as integer)
  end tell
end if
return "off"
"""

_COMMANDS = {"play_pause": "playpause", "next": "next track", "prev": "previous track"}

# The system output volume (0-100) and whether it is muted. Some outputs (HDMI, AirPlay to
# some receivers) have no volume macOS can set: both come back as "missing value".
_VOLUME = 'set s to get volume settings\nreturn (output volume of s as text) & "{sep}" & (output muted of s as text)'


OSASCRIPT_TIMEOUT_S = 5.0
MAX_ARTWORK_BYTES = 5 << 20
MAX_OUTPUT_BYTES = 2 * MAX_ARTWORK_BYTES + 1024    # Apple Music prints artwork in hex
_CGSESSION = Path("/System/Library/CoreServices/Menu Extras/User.menu/Contents/Resources/CGSession")


async def _osascript(script: str, timeout: float = OSASCRIPT_TIMEOUT_S) -> str:
    proc = await asyncio.create_subprocess_exec(
        "osascript", "-e", script,
        stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
    )
    assert proc.stdout is not None and proc.stderr is not None
    remaining = MAX_OUTPUT_BYTES

    async def collect(stream: asyncio.StreamReader) -> bytes:
        nonlocal remaining
        result = bytearray()
        while chunk := await stream.read(min(65536, remaining + 1)):
            if len(chunk) > remaining:
                raise ValueError("osascript output exceeded the byte limit")
            remaining -= len(chunk)
            result += chunk
        return bytes(result)

    async def discard(stream: asyncio.StreamReader) -> None:
        while await stream.read(65536):
            pass

    readers = [asyncio.create_task(collect(stream)) for stream in (proc.stdout, proc.stderr)]
    try:
        # osascript can hang (an app that doesn't answer, a pending permission
        # prompt); without a limit it would stall the media loop for good.
        async with asyncio.timeout(timeout):
            out, err = await asyncio.gather(*readers)
            await proc.wait()
    except (Exception, asyncio.CancelledError):
        try:
            proc.kill()
        except ProcessLookupError:
            pass
        for reader in readers:
            reader.cancel()
        await asyncio.gather(*readers, return_exceptions=True)
        # Drain only the bytes still buffered after kill so the pipe transports can close.
        await asyncio.gather(discard(proc.stdout), discard(proc.stderr))
        await proc.wait()
        raise
    if proc.returncode != 0:
        raise RuntimeError(err.decode(errors="replace").strip())
    return out.decode(errors="replace").strip()


class MacShortcuts(BaseShortcutRunner):
    def open_app(self, target: str) -> None:
        # "Visual Studio Code", a path to a .app, or a bundle id like com.spotify.client
        if "." in target and "/" not in target and " " not in target:
            subprocess.Popen(["open", "-b", target])
        else:
            subprocess.Popen(["open", "-a", target])

    def lock(self) -> None:
        if not _CGSESSION.is_file():
            raise ActionError("not supported")
        try:
            result = subprocess.run([str(_CGSESSION), "-suspend"], timeout=2, stdin=subprocess.DEVNULL,
                                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except (OSError, subprocess.TimeoutExpired):
            raise ActionError("failed") from None
        if result.returncode != 0:
            raise ActionError("failed")

    has_apple_shortcuts = True

    def run_apple_shortcut(self, name: str) -> None:
        # The `shortcuts` command ships with macOS 12 and later.
        subprocess.Popen(["shortcuts", "run", name])


def parse_volume(raw: str) -> int | None:
    """The `_VOLUME` script's answer -> 0-100 (0 while muted), or None when macOS has none."""
    level, _, muted = raw.partition(SEP)
    if not level.strip().isdigit():
        return None
    return 0 if muted.strip() == "true" else max(0, min(100, int(level)))


class MacMedia(MediaProvider):
    """Spotify and Apple Music through AppleScript; the system output volume through
    `get volume settings`. Both players take `set player position` (seconds), so
    can_seek is sent for them; can_volume only when macOS reports a volume."""

    def __init__(self) -> None:
        self._last_app: str | None = None

    @property
    def capabilities(self) -> set[str]:
        return {"media"}

    async def _volume(self) -> int | None:
        try:
            return parse_volume(await _osascript(_VOLUME.format(sep=SEP)))
        except Exception as e:
            log.debug("volume: %s", e)
            return None

    async def now_playing(self) -> NowPlaying:
        np = await self._now_playing()
        volume = await self._volume()
        if volume is not None:
            np.can_volume, np.volume = True, volume
        return np

    async def _now_playing(self) -> NowPlaying:
        paused: NowPlaying | None = None
        for app in PLAYERS:
            try:
                raw = await _osascript(_NOW_PLAYING.format(app=app, sep=SEP))
            except Exception as e:
                log.debug("%s: %s", app, e)
                continue
            parts = raw.split(SEP)
            if len(parts) != 5:
                continue
            state, title, artist, pos, dur = parts
            np = NowPlaying(
                playing=state == "playing", title=title, artist=artist, app=app,
                position_s=int(pos), duration_s=int(dur), can_seek=True,
            )
            if np.playing:
                self._last_app = app
                return np
            paused = paused or np
        if paused:
            self._last_app = paused.app
            return paused
        return NowPlaying(playing=False)

    async def artwork(self) -> bytes | None:
        """Spotify gives a web address for the cover; Music hands over the image itself."""
        app = self._last_app
        try:
            if app == "Spotify":
                url = await _osascript('tell application "Spotify" to return artwork url of current track')
                if not url.startswith("http"):
                    return None
                return await asyncio.to_thread(http_get, url, None, 10, MAX_ARTWORK_BYTES)
            if app == "Music":
                # Printed as «data tdta FFD8...»: four letters of type, then the file in hex.
                raw = await _osascript(
                    'tell application "Music" to return raw data of artwork 1 of current track')
                start, end = raw.find("«data "), raw.rfind("»")
                if start < 0:
                    return None
                hex_start = start + 10      # «data plus the four-character type
                if raw[hex_start:hex_start + 1] == " ":
                    hex_start += 1
                if not 0 < end - hex_start <= 2 * MAX_ARTWORK_BYTES:
                    return None
                return bytes.fromhex(raw[hex_start:end])
        except Exception as e:
            log.debug("cover read failed: %s", e)
        return None

    async def control(self, command: str) -> None:
        verb = _COMMANDS.get(command)
        app = self._last_app
        if not verb:
            raise ActionError("unknown id")
        if not app:
            raise ActionError("no player")
        await _osascript(f'tell application "{app}" to {verb}')

    async def seek(self, seconds: int) -> None:
        app = self._last_app
        if app not in PLAYERS:
            raise ActionError("no player")
        # `seconds` is an int checked by the app against the track's duration: nothing
        # from the board reaches the script as text.
        await _osascript(f'tell application "{app}" to set player position to {int(seconds)}')

    async def set_volume(self, percent: int) -> None:
        level = max(0, min(100, int(percent)))
        # Dragging the volume on the board also unmutes, as the volume keys do.
        await _osascript(f"set volume output volume {level}\nset volume without output muted")
