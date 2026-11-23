"""CPU / RAM / disk / network via psutil. Works on Windows, macOS and Linux."""

from __future__ import annotations

import time
from pathlib import Path
from typing import Any

import psutil

from ..base import StatsProvider


def _system_disk() -> str:
    # C:\ on Windows, / everywhere else.
    return Path.home().anchor or "/"


class PsutilStats(StatsProvider):
    def __init__(self) -> None:
        psutil.cpu_percent(None)  # first call always returns 0; prime it
        self._disk = _system_disk()
        self._last_net = psutil.net_io_counters()
        self._last_t = time.monotonic()

    @property
    def capabilities(self) -> set[str]:
        return {"stats.cpu", "stats.ram", "stats.disk", "stats.net"}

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
                return round(temps[key][0].current, 1)
        return None

    def read(self) -> dict[str, Any]:
        mem = psutil.virtual_memory()
        disk = psutil.disk_usage(self._disk)

        now = time.monotonic()
        net = psutil.net_io_counters()
        dt = max(now - self._last_t, 1e-3)
        up = (net.bytes_sent - self._last_net.bytes_sent) * 8 / 1000 / dt
        down = (net.bytes_recv - self._last_net.bytes_recv) * 8 / 1000 / dt
        self._last_net, self._last_t = net, now

        return {
            "cpu": {"load": round(psutil.cpu_percent(None), 1), "temp": self._cpu_temp()},
            "ram": {"used_mb": (mem.total - mem.available) // 2**20, "total_mb": mem.total // 2**20},
            "disk": {"used_gb": round(disk.used / 2**30, 1), "total_gb": round(disk.total / 2**30, 1)},
            "net": {"up_kbps": round(max(up, 0), 1), "down_kbps": round(max(down, 0), 1)},
        }
