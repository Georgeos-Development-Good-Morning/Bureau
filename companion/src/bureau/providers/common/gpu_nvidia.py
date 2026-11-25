"""NVIDIA GPU stats through NVML. Needs the `nvidia` extra and an NVIDIA driver.

Works on Windows and Linux. On a Mac (or a PC without an NVIDIA card) it simply
reports no capabilities, so the board hides the GPU tile.
"""

from __future__ import annotations

from typing import Any

from ..base import StatsProvider
from .stats import plausible_temp


class NvidiaGpu(StatsProvider):
    def __init__(self) -> None:
        self._nv = None
        self._handle = None
        try:
            import pynvml  # from nvidia-ml-py

            pynvml.nvmlInit()
            self._handle = pynvml.nvmlDeviceGetHandleByIndex(0)
            self._nv = pynvml
        except Exception:
            self._nv = None

    @property
    def capabilities(self) -> set[str]:
        return {"stats.gpu"} if self._nv else set()

    def read(self) -> dict[str, Any]:
        if not self._nv:
            return {}
        nv, h = self._nv, self._handle
        # Each reading on its own: a card that won't report its temperature
        # (some laptops, vGPUs) still shows its load, and the missing one is null.
        out: dict[str, Any] = {"load": None, "vram_used_mb": None, "vram_total_mb": None, "temp": None}
        try:
            out["load"] = float(nv.nvmlDeviceGetUtilizationRates(h).gpu)
        except Exception:
            pass
        try:
            mem = nv.nvmlDeviceGetMemoryInfo(h)
            out["vram_used_mb"], out["vram_total_mb"] = mem.used // 2**20, mem.total // 2**20
        except Exception:
            pass
        try:
            out["temp"] = plausible_temp(nv.nvmlDeviceGetTemperature(h, nv.NVML_TEMPERATURE_GPU))
        except Exception:
            pass
        return {"gpu": out}
