"""Interfaces every OS implements.

The core app only talks to these. Each OS folder (windows/, macos/) provides
its own versions, and common/ holds the ones that work everywhere.

Rule of thumb: if a provider can't do something on this machine, it leaves
the capability out instead of raising. The board then hides that widget.
"""

from __future__ import annotations

from abc import ABC, abstractmethod
from dataclasses import dataclass
from typing import Any


class ActionError(RuntimeError):
    """An action from the board that couldn't be done, with a short reason for the board.

    The message is shown on the board ("Failed · not found"), so keep it to one of the
    standard reasons in PROTOCOL.md (`action_result`) and never put a path, a command line
    or anything else from the config in it.
    """


class Provider(ABC):
    @property
    @abstractmethod
    def capabilities(self) -> set[str]:
        """Capabilities this provider can actually deliver on this machine."""


class StatsProvider(Provider):
    @abstractmethod
    def read(self) -> dict[str, Any]:
        """Return the `stats` payload sections this provider covers."""


@dataclass
class NowPlaying:
    playing: bool
    title: str | None = None
    artist: str | None = None
    app: str | None = None
    position_s: int | None = None
    duration_s: int | None = None
    album: str | None = None           # for the lyrics lookup only: never sent in `media`
    # Only set where the provider really can (see PROTOCOL.md, `media`); None = not sent.
    can_seek: bool | None = None       # the player takes a new position (needs duration_s)
    can_volume: bool | None = None     # the system output volume can be set (needs volume)
    volume: int | None = None          # system output volume, 0-100

    def to_payload(self) -> dict[str, Any]:
        # The computer's volume is known with or without a track.
        sound: dict[str, Any] = {}
        if self.volume is not None and self.can_volume:
            sound = {"can_volume": True, "volume": max(0, min(100, int(self.volume)))}
        if not self.playing and not self.title:
            return {"playing": False, **sound}
        out = {k: v for k, v in self.__dict__.items()
               if v is not None and k not in ("can_seek", "can_volume", "volume", "album")}
        if self.can_seek and self.duration_s:
            out["can_seek"] = True
        return {**out, **sound}


class MediaProvider(Provider):
    @abstractmethod
    async def now_playing(self) -> NowPlaying: ...

    @abstractmethod
    async def control(self, command: str) -> None:
        """command is one of: play_pause, next, prev."""

    async def seek(self, seconds: int) -> None:
        """Move the current track to `seconds` (already checked against its duration)."""
        raise ActionError("not supported")

    async def set_volume(self, percent: int) -> None:
        """Set the system output volume, 0-100."""
        raise ActionError("not supported")

    async def artwork(self) -> bytes | None:
        """The current track's cover as an image file (JPEG, PNG...), if the OS offers one."""
        return None


@dataclass
class Shortcut:
    id: str
    label: str
    kind: str          # "url" | "app" | "keys" | "command" | "lock"
    target: str = ""   # URL, app name/path, key combo like "ctrl+shift+m", or shell command
    icon: str = ""


class ShortcutRunner(Provider):
    @abstractmethod
    def run(self, shortcut: Shortcut) -> None:
        """Start the shortcut. Returning means it started (not that it finished);
        raise ActionError (or OSError) when it couldn't be started."""

    # True where `run_apple_shortcut` works (macOS). Used for Apple Home lights.
    has_apple_shortcuts = False

    def run_apple_shortcut(self, name: str) -> None:
        """Run a shortcut from Apple's Shortcuts app by name."""
        raise NotImplementedError


class NullMedia(MediaProvider):
    """Used when an OS has no media support yet."""

    @property
    def capabilities(self) -> set[str]:
        return set()

    async def now_playing(self) -> NowPlaying:
        return NowPlaying(playing=False)

    async def control(self, command: str) -> None:
        pass
