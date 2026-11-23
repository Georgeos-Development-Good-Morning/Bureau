"""NVIDIA GPU stats through NVML. Needs the `nvidia` extra and an NVIDIA driver.

Works on Windows and Linux. On a Mac (or a PC without an NVIDIA card) it simply
reports no capabilities, so the board hides the GPU tile.
"""

from __future__ import annotations

from typing import Any

from ..base import StatsProvider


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
        try:
            util = nv.nvmlDeviceGetUtilizationRates(h)
            mem = nv.nvmlDeviceGetMemoryInfo(h)
            temp = nv.nvmlDeviceGetTemperature(h, nv.NVML_TEMPERATURE_GPU)
        except Exception:
            return {"gpu": {"load": None, "vram_used_mb": None, "vram_total_mb": None, "temp": None}}
        return {"gpu": {
            "load": float(util.gpu),
            "vram_used_mb": mem.used // 2**20,
            "vram_total_mb": mem.total // 2**20,
            "temp": temp,
        }}
