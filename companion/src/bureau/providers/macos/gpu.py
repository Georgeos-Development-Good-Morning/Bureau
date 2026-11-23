"""GPU load on Apple Silicon (and Intel Macs), without sudo.

`ioreg` reports each graphics accelerator's "PerformanceStatistics", which
include how busy the GPU is and how much memory it is using. Apple Silicon
shares memory between the CPU and GPU, so there is no separate VRAM total, and
no temperature is exposed this way.
"""

from __future__ import annotations

import re
import subprocess
from typing import Any

from ..base import StatsProvider

_COMMAND = ["ioreg", "-r", "-d", "1", "-w", "0", "-c", "IOAccelerator"]
_LOAD = re.compile(r'"Device Utilization %"\s*=\s*(\d+)')
_MEMORY = re.compile(r'"In use system memory"\s*=\s*(\d+)')


def parse_ioreg(text: str) -> dict[str, Any] | None:
    """ioreg output -> the `gpu` stats section, or None if there is no usable GPU entry."""
    loads = [int(m) for m in _LOAD.findall(text)]
    if not loads:
        return None
    memory = [int(m) for m in _MEMORY.findall(text)]
    return {
        "load": float(max(loads)),                       # busiest GPU, if there are several
        "vram_used_mb": max(memory) // 2**20 if memory else None,
        "vram_total_mb": None,
        "temp": None,
    }


class AppleGpu(StatsProvider):
    def __init__(self) -> None:
        self._works = self._read() is not None

    def _read(self) -> dict[str, Any] | None:
        try:
            out = subprocess.run(_COMMAND, capture_output=True, text=True, timeout=3).stdout
        except Exception:
            return None
        return parse_ioreg(out)

    @property
    def capabilities(self) -> set[str]:
        return {"stats.gpu"} if self._works else set()

    def read(self) -> dict[str, Any]:
        gpu = self._read()
        return {"gpu": gpu or {"load": None, "vram_used_mb": None, "vram_total_mb": None, "temp": None}}
