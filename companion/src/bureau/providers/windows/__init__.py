"""Windows providers."""

from __future__ import annotations

import ctypes
import logging
import os
import subprocess
from typing import Callable, Sequence

from ... import art
from ..base import ActionError, MediaProvider, NowPlaying
from ..common.shortcuts import BaseShortcutRunner

log = logging.getLogger(__name__)

CMD_METACHARS = set('&|<>^%"\r\n')

INPUT_KEYBOARD = 1
KEYEVENTF_EXTENDEDKEY = 0x0001
KEYEVENTF_KEYUP = 0x0002

# Named key aliases (matching pynput's Key names so configs are portable across OSes) -> Win32 VK_*.
_VK: dict[str, int] = {
    "backspace": 0x08, "tab": 0x09, "enter": 0x0D, "return": 0x0D,
    "shift": 0x10, "shift_l": 0xA0, "shift_r": 0xA1,
    "ctrl": 0x11, "control": 0x11, "ctrl_l": 0xA2, "ctrl_r": 0xA3,
    "alt": 0x12, "option": 0x12, "alt_l": 0xA4, "alt_r": 0xA5, "alt_gr": 0xA5,
    "pause": 0x13, "caps_lock": 0x14, "esc": 0x1B, "escape": 0x1B, "space": 0x20,
    "page_up": 0x21, "page_down": 0x22, "end": 0x23, "home": 0x24,
    "left": 0x25, "up": 0x26, "right": 0x27, "down": 0x28,
    "print_screen": 0x2C, "insert": 0x2D, "delete": 0x2E,
    "win": 0x5B, "cmd": 0x5B, "super": 0x5B, "command": 0x5B, "cmd_l": 0x5B, "win_l": 0x5B,
    "cmd_r": 0x5C, "win_r": 0x5C, "menu": 0x5D,
    "num_lock": 0x90, "scroll_lock": 0x91,
    "media_volume_mute": 0xAD, "media_volume_down": 0xAE, "media_volume_up": 0xAF,
    "media_next": 0xB0, "media_previous": 0xB1, "media_stop": 0xB2, "media_play_pause": 0xB3,
    **{f"f{n}": 0x6F + n for n in range(1, 25)},
}
_CHAR_ALIAS = {"plus": "+", "minus": "-", "equal": "=", "equals": "="}
_EXTENDED_VKS = frozenset({
    0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2C, 0x2D, 0x2E,
    0x5B, 0x5C, 0x5D, 0xA3, 0xA5, 0xAD, 0xAE, 0xAF, 0xB0, 0xB1, 0xB2, 0xB3,
})


class _MOUSEINPUT(ctypes.Structure):
    _fields_ = [
        ("dx", ctypes.c_int32), ("dy", ctypes.c_int32), ("mouseData", ctypes.c_uint32),
        ("dwFlags", ctypes.c_uint32), ("time", ctypes.c_uint32), ("dwExtraInfo", ctypes.c_size_t),
    ]


class _KEYBDINPUT(ctypes.Structure):
    _fields_ = [
        ("wVk", ctypes.c_uint16), ("wScan", ctypes.c_uint16), ("dwFlags", ctypes.c_uint32),
        ("time", ctypes.c_uint32), ("dwExtraInfo", ctypes.c_size_t),
    ]


class _HARDWAREINPUT(ctypes.Structure):
    _fields_ = [("uMsg", ctypes.c_uint32), ("wParamL", ctypes.c_uint16), ("wParamH", ctypes.c_uint16)]


class _INPUT_UNION(ctypes.Union):
    _fields_ = [("mi", _MOUSEINPUT), ("ki", _KEYBDINPUT), ("hi", _HARDWAREINPUT)]


class _INPUT(ctypes.Structure):
    _anonymous_ = ("_u",)
    _fields_ = [("type", ctypes.c_uint32), ("_u", _INPUT_UNION)]


def _vk_scan_char(ch: str) -> int:
    user32 = ctypes.WinDLL("user32", use_last_error=True)
    user32.VkKeyScanW.argtypes = [ctypes.c_wchar]
    user32.VkKeyScanW.restype = ctypes.c_short
    return int(user32.VkKeyScanW(ch))


def parse_windows_combo(combo: str, vk_scan: Callable[[str], int] | None = None) -> list[int]:
    """Parse a combo like 'ctrl+shift+m' into Win32 virtual-key codes."""
    raw = combo.strip()
    if not raw:
        raise ActionError("not configured")
    scan = _vk_scan_char if vk_scan is None else vk_scan
    vks: list[int] = []
    for part in raw.lower().split("+"):
        part = part.strip()
        if not part:
            raise ActionError("not configured")
        if part in _VK:
            vks.append(_VK[part])
            continue
        ch = _CHAR_ALIAS.get(part, part)
        if len(ch) != 1:
            raise ActionError("not configured")
        if "a" <= ch <= "z":
            vks.append(ord(ch.upper()))
        elif "0" <= ch <= "9":
            vks.append(ord(ch))
        else:
            scanned = scan(ch)
            if scanned == -1 or (scanned & 0xFF) == 0xFF:
                raise ActionError("not configured")
            vks.append(scanned & 0xFF)
    return vks


def send_keys_windows(vks: Sequence[int]) -> None:
    """Press every key in `vks` down in order, then release in reverse order via SendInput."""
    if not vks:
        raise ActionError("not configured")
    events = (_INPUT * (len(vks) * 2))()
    idx = 0
    for vk in vks:
        flags = KEYEVENTF_EXTENDEDKEY if vk in _EXTENDED_VKS else 0
        events[idx] = _INPUT(type=INPUT_KEYBOARD, ki=_KEYBDINPUT(wVk=vk, dwFlags=flags))
        idx += 1
    for vk in reversed(vks):
        flags = KEYEVENTF_KEYUP | (KEYEVENTF_EXTENDEDKEY if vk in _EXTENDED_VKS else 0)
        events[idx] = _INPUT(type=INPUT_KEYBOARD, ki=_KEYBDINPUT(wVk=vk, dwFlags=flags))
        idx += 1
    user32 = ctypes.WinDLL("user32", use_last_error=True)
    user32.SendInput.argtypes = [ctypes.c_uint32, ctypes.POINTER(_INPUT), ctypes.c_int]
    user32.SendInput.restype = ctypes.c_uint32
    sent = user32.SendInput(len(events), events, ctypes.sizeof(_INPUT))
    if sent != len(events):
        raise ActionError("permission denied")


class WindowsShortcuts(BaseShortcutRunner):
    is_windows = True

    def press_keys(self, combo: str) -> None:
        # Uses Win32 SendInput directly instead of pynput so the Windows release never
        # bundles pynput's global keyboard-hook (SetWindowsHookEx) modules.
        send_keys_windows(parse_windows_combo(combo))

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
                raise ActionError("not configured")
            cmd = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32", "cmd.exe")
            subprocess.Popen([cmd, "/c", "start", "", target], shell=False)

    def lock(self) -> None:
        if not ctypes.windll.user32.LockWorkStation():  # type: ignore[attr-defined]
            raise ActionError("permission denied")


TICKS_PER_S = 10_000_000   # WinRT TimeSpan / position unit: 100 ns


class WindowsMedia(MediaProvider):
    """System-wide now playing through Windows' media session API.

    Covers Spotify, browsers, the Media Player app, and anything else that
    shows up in the Windows volume flyout. Needs the `windows-media` extra.

    Seeking: only when the session says it takes a new position
    (PlaybackInfo.Controls.IsPlaybackPositionEnabled); many browser players and some apps
    don't. Volume: not supported here (setting the endpoint volume needs the Core Audio COM
    interfaces, i.e. pycaw/comtypes, which Bureau doesn't depend on), so can_volume is never sent.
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
            try:
                can_seek = bool(info.controls.is_playback_position_enabled)
            except Exception:                 # an older winrt projection: don't claim it
                can_seek = False
            return NowPlaying(
                playing=info.playback_status == self._status.PLAYING,
                title=props.title or None,
                artist=props.artist or None,
                app=app or None,
                album=getattr(props, "album_title", None) or None,
                position_s=int(tl.position.total_seconds()) if tl.position else None,
                duration_s=int(tl.end_time.total_seconds()) if tl.end_time else None,
                can_seek=can_seek,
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
            if stream.size > art.MAX_COVER_BYTES:   # the app says how big; don't allocate whatever it says
                return None
            buf = Buffer(stream.size)
            await stream.read_async(buf, buf.capacity, InputStreamOptions.READ_AHEAD)
            return bytes(memoryview(buf)[: buf.length])
        except Exception as e:
            log.debug("cover read failed: %s", e)
            return None

    async def control(self, command: str) -> None:
        if not self._manager_cls:
            raise ActionError("no player")
        s = await self._session()
        if s is None:
            raise ActionError("no player")
        if command == "play_pause":
            ok = await s.try_toggle_play_pause_async()
        elif command == "next":
            ok = await s.try_skip_next_async()
        elif command == "prev":
            ok = await s.try_skip_previous_async()
        else:
            raise ActionError("unknown id")
        if ok is False:                     # the Try* calls say whether the app took it
            raise ActionError("player refused")

    async def seek(self, seconds: int) -> None:
        if not self._manager_cls:
            raise ActionError("no player")
        s = await self._session()
        if s is None:
            raise ActionError("no player")
        if not s.get_playback_info().controls.is_playback_position_enabled:
            raise ActionError("not supported")
        # Positions are on the session's timeline, which may not start at 0.
        start = s.get_timeline_properties().start_time
        base = start.total_seconds() if start else 0.0
        if not await s.try_change_playback_position_async(int((base + seconds) * TICKS_PER_S)):
            raise ActionError("player refused")
