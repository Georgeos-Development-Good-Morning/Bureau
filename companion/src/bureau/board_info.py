"""`bureau board-info`: the board's own health numbers, from its last `diag` message.

While connected, the board sends `diag` every minute (PROTOCOL.md). The running
companion keeps the last one in board-diag.json in its config folder; this reads that
file, so it works without opening a second connection to the board.
"""

from __future__ import annotations

import json
import time
from pathlib import Path
from typing import Any

from .paths import config_dir
from .protocol import printable

DIAG_FILE = "board-diag.json"
STALE_S = 180          # three missed messages: the companion is probably not connected


def diag_path() -> Path:
    return config_dir() / DIAG_FILE


def read(path: Path | None = None) -> dict[str, Any] | None:
    try:
        data = json.loads((path or diag_path()).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    return data if isinstance(data, dict) else None


def _kib(n: Any) -> str:
    return f"{n / 1024:,.1f} KiB" if isinstance(n, (int, float)) else "—"


def _duration(s: Any) -> str:
    if not isinstance(s, (int, float)) or s < 0:
        return "—"
    s = int(s)
    d, h, m = s // 86400, s // 3600 % 24, s // 60 % 60
    if s < 60:
        return f"{s} s"
    return f"{d} d {h} h {m} min" if d else f"{h} h {m} min" if h else f"{m} min {s % 60} s"


def describe(diag: dict[str, Any], now: float | None = None) -> list[str]:
    """Human-readable lines. Unknown values show as "—", never 0."""
    now = time.time() if now is None else now
    heap = diag.get("heap") if isinstance(diag.get("heap"), dict) else {}
    received = diag.get("received_at")
    age = int(now - received) if isinstance(received, (int, float)) else None
    lines = []
    when = "—" if age is None else f"{_duration(max(age, 0))} ago"
    if age is not None and age > STALE_S:
        when += " (old: is the companion connected to the board?)"
    lines.append(f"received:              {when}")
    lines.append(f"firmware:              {printable(diag.get('firmware', '—'), 32)}")
    lines.append(f"uptime:                {_duration(diag.get('uptime_s'))}")
    lines.append(f"last reset:            {printable(diag.get('reset_reason', '—'), 32)}")
    rssi = diag.get("rssi")
    lines.append(f"Wi-Fi signal:          {f'{rssi} dBm' if isinstance(rssi, int) else '—'}")
    lines.append(f"internal RAM free:     {_kib(heap.get('internal_free'))}"
                 f" (lowest since boot {_kib(heap.get('internal_min_free'))},"
                 f" largest block {_kib(heap.get('internal_largest'))})")
    lines.append(f"PSRAM free:            {_kib(heap.get('psram_free'))}"
                 f" (lowest since boot {_kib(heap.get('psram_min_free'))})")
    stack = diag.get("httpd_stack_free")
    lines.append(f"web server stack left: {f'{stack} B' if isinstance(stack, int) else '—'}")
    objs = diag.get("lv_objects")
    lines.append(f"LVGL objects:          {objs if isinstance(objs, int) else '—'}")
    return lines


def main(path: Path | None = None) -> int:
    path = path or diag_path()
    diag = read(path)
    if diag is None:
        print(f"no board diagnostics yet ({path}).")
        print("The companion writes them while it is connected to a board whose firmware sends "
              "`diag` (every minute). Run `bureau` and try again in a minute.")
        return 1
    print(f"board diagnostics ({path}):")
    for line in describe(diag):
        print(f"  {line}")
    return 0
