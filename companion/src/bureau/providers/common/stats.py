"""CPU / RAM / disk / network via psutil. Works on Windows, macOS and Linux.

A value this machine can't measure is sent as null, never 0: the board shows
"--" for null, while a 0 would look like a real reading. Each section is read
on its own, so one failing call doesn't take the other tiles with it.
"""

from __future__ import annotations

import logging
import time
from pathlib import Path
from typing import Any

import psutil

from ..base import StatsProvider

log = logging.getLogger(__name__)

NULL_SECTIONS: dict[str, dict[str, None]] = {
    "cpu": {"load": None, "temp": None},
    "ram": {"used_mb": None, "total_mb": None},
    "disk": {"used_gb": None, "total_gb": None},
    "net": {"up_kbps": None, "down_kbps": None},
}


def plausible_temp(value: Any) -> float | None:
    """A sensor reading in °C, or None for the 0 / -273 / 255 some drivers report when they have none."""
    try:
        t = float(value)
    except (TypeError, ValueError):
        return None
    if t != t or not 1.0 <= t <= 150.0:     # NaN, "no sensor" placeholders, garbage
        return None
    return round(t, 1)


def _system_disk() -> str:
    # C:\ on Windows, / everywhere else.
    return Path.home().anchor or "/"


class PsutilStats(StatsProvider):
    def __init__(self) -> None:
        psutil.cpu_percent(None)  # first call always returns 0; prime it
        self._disk = _system_disk()
        self._last_net = self._net_counters()
        self._last_t = time.monotonic()
        self._failed: set[str] = set()   # sections whose failure was already logged

    @property
    def capabilities(self) -> set[str]:
        return {"stats.cpu", "stats.ram", "stats.disk", "stats.net"}

    @staticmethod
    def _net_counters():
        try:
            return psutil.net_io_counters()   # None on a machine with no network interface
        except Exception:
            return None

    def _cpu_temp(self) -> float | None:
        # Only Linux (and some BSDs) expose this through psutil.
        # Windows/macOS providers can override with their own source later.
        fn = getattr(psutil, "sensors_temperatures", None)
        if fn is None:
            return None
        try:
            temps = fn()
        except Exception:
            return None
        for key in ("coretemp", "k10temp", "cpu_thermal", "acpitz"):
            if temps.get(key):
                return plausible_temp(temps[key][0].current)
        return None

    def _cpu(self) -> dict[str, Any]:
        return {"load": round(psutil.cpu_percent(None), 1), "temp": self._cpu_temp()}

    def _ram(self) -> dict[str, Any]:
        mem = psutil.virtual_memory()
        return {"used_mb": (mem.total - mem.available) // 2**20, "total_mb": mem.total // 2**20}

    def _disk_usage(self) -> dict[str, Any]:
        disk = psutil.disk_usage(self._disk)
        return {"used_gb": round(disk.used / 2**30, 1), "total_gb": round(disk.total / 2**30, 1)}

    def _net(self) -> dict[str, Any]:
        now = time.monotonic()
        net = self._net_counters()
        last, last_t = self._last_net, self._last_t
        self._last_net, self._last_t = net, now
        if net is None or last is None:
            return dict(NULL_SECTIONS["net"])
        dt = max(now - last_t, 1e-3)
        up = (net.bytes_sent - last.bytes_sent) * 8 / 1000 / dt
        down = (net.bytes_recv - last.bytes_recv) * 8 / 1000 / dt
        if up < 0 or down < 0:      # counters reset (interface went away): no honest number
            return dict(NULL_SECTIONS["net"])
        return {"up_kbps": round(up, 1), "down_kbps": round(down, 1)}

    def read(self) -> dict[str, Any]:
        out: dict[str, Any] = {}
        for name, fn in (("cpu", self._cpu), ("ram", self._ram), ("disk", self._disk_usage), ("net", self._net)):
            try:
                out[name] = fn()
                self._failed.discard(name)
            except Exception as e:
                if name not in self._failed:     # once, not every second
                    log.warning("%s stats unavailable: %s", name, e)
                    self._failed.add(name)
                out[name] = dict(NULL_SECTIONS[name])
        return out
