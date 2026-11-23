"""Picks the right providers for the OS the companion is running on.

This is the only place in the app that checks sys.platform.
"""

from __future__ import annotations

import sys
from dataclasses import dataclass, field

from .base import MediaProvider, NullMedia, ShortcutRunner, StatsProvider


@dataclass
class Providers:
    os_name: str
    stats: list[StatsProvider]
    media: MediaProvider
    shortcuts: ShortcutRunner
    extra_capabilities: set[str] = field(default_factory=set)

    @property
    def capabilities(self) -> set[str]:
        caps = set(self.extra_capabilities)
        for p in (*self.stats, self.media, self.shortcuts):
            caps |= p.capabilities
        return caps


def os_name(platform: str | None = None) -> str:
    p = platform or sys.platform
    if p == "win32":
        return "windows"
    if p == "darwin":
        return "macos"
    return "linux"


def load(platform: str | None = None) -> Providers:
    from .common.gpu_nvidia import NvidiaGpu
    from .common.stats import PsutilStats

    name = os_name(platform)
    stats: list[StatsProvider] = [PsutilStats()]

    if name == "windows":
        from .windows import WindowsMedia, WindowsShortcuts

        stats.append(NvidiaGpu())
        return Providers(name, stats, WindowsMedia(), WindowsShortcuts())

    if name == "macos":
        from .macos import MacMedia, MacShortcuts

        # TODO: Apple Silicon GPU stats (needs a helper; powermetrics requires sudo).
        return Providers(name, stats, MacMedia(), MacShortcuts())

    from .linux import LinuxShortcuts

    stats.append(NvidiaGpu())
    return Providers(name, stats, NullMedia(), LinuxShortcuts())
