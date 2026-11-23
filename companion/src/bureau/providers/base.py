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

    def to_payload(self) -> dict[str, Any]:
        if not self.playing and not self.title:
            return {"playing": False}
        return {k: v for k, v in self.__dict__.items() if v is not None}


class MediaProvider(Provider):
    @abstractmethod
    async def now_playing(self) -> NowPlaying: ...

    @abstractmethod
    async def control(self, command: str) -> None:
        """command is one of: play_pause, next, prev."""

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
    def run(self, shortcut: Shortcut) -> None: ...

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
