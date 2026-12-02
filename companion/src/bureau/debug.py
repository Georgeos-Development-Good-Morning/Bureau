"""`bureau screenshot [out.png]` and `bureau perf`: the board's debug pages.

They only answer while "Debug pages" is switched on in the board's Settings > Computer
(off by default), and only to a paired computer's token (X-Bureau-Token, as for `bureau
update`). A screenshot shows whatever is on the board's screen. See PROTOCOL.md.

Like the firmware update, these go straight to the board, never through the system's
proxy, and the token is never printed.
"""

from __future__ import annotations

import io
import json
import math
import struct
import time
from pathlib import Path
from typing import Any

from . import redact, tls
from .board import BoardLink, certificate_changed
from .paths import atomic_write_bytes
from .protocol import printable

BMP_HEADER = 66
BMP_PIXELS = 800 * 480 * 2
MAX_BMP = BMP_HEADER + BMP_PIXELS
MAX_JSON = 64 * 1024
NOT_ON = "is Settings > Computer > Debug pages on?"


def _get(link: BoardLink, path: str, limit: int, timeout: float = 15.0) -> bytes | None:
    """The body of GET `path` from the board, or None (after saying why)."""
    if not link.token and not link.credential_error:
        print("no board token set; run `bureau pair` first")
        return None
    try:
        status, body = link.request("GET", path, timeout=timeout, limit=limit)
    except Exception as e:
        if certificate_changed(e):
            print(f"couldn't reach the board: {tls.CHANGED_HINT}")
            return None
        print(f"couldn't reach the board: {printable(redact.scrub(e, [link.token]), 200)}")
        return None
    if status != 200:
        why = printable(redact.scrub(body.decode(errors="replace"), [link.token]), 200).strip()
        hint = f" ({NOT_ON})" if status == 403 else ""
        print(f"the board refused: {status} {why}{hint}")
        return None
    if len(body) > limit:
        print("the board's answer is too big to be right; not using it")
        return None
    return body


def _valid_bmp(bmp: bytes) -> bool:
    # The firmware emits exactly one BMP layout (hub_bmp_header in hub_proto.c).
    return (len(bmp) == MAX_BMP and bmp[:2] == b"BM"
            and struct.unpack_from("<IIIIiiHHII", bmp, 2)
            == (MAX_BMP, 0, BMP_HEADER, 40, 800, -480, 1, 16, 3, BMP_PIXELS)
            and bmp[38:54] == bytes(16)
            and struct.unpack_from("<III", bmp, 54) == (0xF800, 0x07E0, 0x001F))


def bmp_to_png(bmp: bytes) -> bytes | None:
    """The BMP as PNG bytes, or None when Pillow isn't installed (or can't read it)."""
    if not _valid_bmp(bmp):
        return None
    try:
        from PIL import Image
    except ImportError:
        return None
    try:
        with Image.open(io.BytesIO(bmp), formats=["BMP"]) as im:
            out = io.BytesIO()
            im.convert("RGB").save(out, "PNG")
            return out.getvalue()
    except Exception:
        return None


def default_name() -> str:
    return time.strftime("bureau-screenshot-%Y%m%d-%H%M%S.png")


def screenshot(link: BoardLink, out: str | None = None) -> bool:
    bmp = _get(link, "/debug/screenshot", MAX_BMP)
    if bmp is None:
        return False
    if not _valid_bmp(bmp):
        print("the board's answer is not an image")
        return False
    path = Path(out or default_name())
    data = bmp
    png = bmp_to_png(bmp) if path.suffix.lower() == ".png" else None
    if path.suffix.lower() == ".png" and png is None:
        path = path.with_suffix(".bmp")
        print("Pillow isn't installed (uv sync --extra art): saving a .bmp instead")
    elif png is not None:
        data = png
    try:
        atomic_write_bytes(path, data)
    except OSError as e:
        print(f"can't write {path}: {e}")
        return False
    print(f"saved {path} ({len(data) / 1024:.0f} KB). It shows what is on the board's screen.")
    return True


def _n(v: Any) -> str:
    return f"{v:,}" if isinstance(v, int) and not isinstance(v, bool) else "—"


def _kib(v: Any) -> str:
    return f"{v / 1024:,.1f} KiB" if _finite(v) else "—"


def _ms(us: Any) -> str:
    return f"{us / 1000:.1f} ms" if _finite(us) else "—"


def _finite(value: Any) -> bool:
    try:
        return type(value) in (int, float) and math.isfinite(value)
    except OverflowError:
        return False


def format_perf(d: dict[str, Any]) -> str:
    """The board's /debug/perf as text. Unknown values show as —, never as 0."""
    heap = d.get("heap") if isinstance(d.get("heap"), dict) else {}
    f = d.get("frames") if isinstance(d.get("frames"), dict) else {}
    t = d.get("touch") if isinstance(d.get("touch"), dict) else {}
    up = d.get("uptime_s")
    fps = f.get("fps")
    rate = f"{fps:.1f}" if _finite(fps) else "—"
    lines = [
        f"firmware     {printable(d.get('firmware', '—'), 32)}   up {_n(up)} s   "
        f"reset {printable(d.get('reset_reason', '—'), 24)}",
        f"frames       {rate} fps over {_n(f.get('window_s'))} s "
        f"({_n(f.get('count'))} refreshes; {_n(f.get('total_since_boot'))} since boot)",
        f"  refresh    avg {_ms(f.get('refresh_avg_us'))}   max {_ms(f.get('refresh_max_us'))}",
        f"  flush      avg {_ms(f.get('flush_avg_us'))}   max {_ms(f.get('flush_max_us'))}"
        f"   {_n(f.get('flushes'))} areas, {_n(f.get('flush_kb'))} KiB",
        f"  slowest LVGL pass since boot  {_ms(f.get('handler_max_us_since_boot'))}",
    ]
    if "last_x" in t:
        lines.append(f"touch        {_n(t.get('count'))} presses; last at "
                     f"({_n(t.get('last_x'))}, {_n(t.get('last_y'))}), {_n(t.get('last_age_s'))} s ago")
    else:
        lines.append(f"touch        {_n(t.get('count'))} presses; none since boot")
    lines += [
        f"internal RAM {_kib(heap.get('internal_free'))} free, lowest {_kib(heap.get('internal_min_free'))}, "
        f"largest block {_kib(heap.get('internal_largest'))}",
        f"PSRAM        {_kib(heap.get('psram_free'))} free, lowest {_kib(heap.get('psram_min_free'))}",
        f"stacks free  lvgl {_n(d.get('lvgl_stack_free'))} B   httpd {_n(d.get('httpd_stack_free'))} B",
        f"LVGL objects {_n(d.get('lv_objects'))}   Wi-Fi {_n(d.get('rssi'))} dBm",
    ]
    return "\n".join(lines)


def perf(link: BoardLink, as_json: bool = False) -> bool:
    body = _get(link, "/debug/perf", MAX_JSON)
    if body is None:
        return False
    try:
        data = json.loads(body)
    except (ValueError, RecursionError):
        data = None
    if not isinstance(data, dict):
        print("the board's answer is not the numbers expected")
        return False
    for field in ("firmware", "reset_reason"):
        if isinstance(data.get(field), str):
            data[field] = redact.scrub(data[field], [link.token])
    output = json.dumps(data, indent=2, ensure_ascii=True) if as_json else format_perf(data)
    print(redact.scrub(output, [link.token]))
    return True
