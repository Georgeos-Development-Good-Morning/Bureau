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
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

from . import tls
from .protocol import printable

_direct = urllib.request.build_opener(urllib.request.ProxyHandler({}))

MAX_BMP = 4 * 1024 * 1024        # 800x480x2 is 768 KB; anything near this is not a screenshot
MAX_JSON = 64 * 1024
NOT_ON = "is Settings > Computer > Debug pages on?"


def _get(host: str, port: int, token: str, path: str, limit: int, timeout: float = 15.0, *,
         cert: str = "", tls_port: int = tls.TLS_PORT) -> bytes | None:
    """The body of GET `path` from the board, or None (after saying why). `cert`: the board's
    saved certificate: then over https, trusting it alone (tls.py)."""
    if not token:
        print("no board token set; run `bureau pair` first")
        return None
    req = urllib.request.Request(f"{tls.base_url(host, port, cert, tls_port)}{path}", headers={"X-Bureau-Token": token})
    try:
        with (tls.opener(cert) if cert else _direct).open(req, timeout=timeout) as resp:
            body = resp.read(limit + 1)
    except urllib.error.HTTPError as e:
        why = printable(e.read(2048).decode(errors="replace"), 200).strip()
        hint = f" ({NOT_ON})" if e.code == 403 else ""
        print(f"the board refused: {e.code} {why}{hint}")
        return None
    except Exception as e:
        if tls.is_changed(e) or tls.is_changed(getattr(e, "reason", None)):
            print(f"couldn't reach the board: {tls.CHANGED_HINT}")
            return None
        print(f"couldn't reach the board: {e}")
        return None
    if len(body) > limit:
        print("the board's answer is too big to be right; not using it")
        return None
    return body


def bmp_to_png(bmp: bytes) -> bytes | None:
    """The BMP as PNG bytes, or None when Pillow isn't installed (or can't read it)."""
    try:
        from PIL import Image
    except ImportError:
        return None
    try:
        with Image.open(io.BytesIO(bmp)) as im:
            out = io.BytesIO()
            im.convert("RGB").save(out, "PNG")
            return out.getvalue()
    except Exception:
        return None


def default_name() -> str:
    return time.strftime("bureau-screenshot-%Y%m%d-%H%M%S.png")


def screenshot(host: str, port: int, token: str, out: str | None = None, *,
               cert: str = "", tls_port: int = tls.TLS_PORT) -> bool:
    bmp = _get(host, port, token, "/debug/screenshot", MAX_BMP, cert=cert, tls_port=tls_port)
    if bmp is None:
        return False
    if bmp[:2] != b"BM":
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
        path.write_bytes(data)
    except OSError as e:
        print(f"can't write {path}: {e}")
        return False
    print(f"saved {path} ({len(data) / 1024:.0f} KB). It shows what is on the board's screen.")
    return True


def _n(v: Any) -> str:
    return f"{v:,}" if isinstance(v, int) and not isinstance(v, bool) else "—"


def _kib(v: Any) -> str:
    return f"{v / 1024:,.1f} KiB" if isinstance(v, (int, float)) and not isinstance(v, bool) else "—"


def _ms(us: Any) -> str:
    return f"{us / 1000:.1f} ms" if isinstance(us, (int, float)) and not isinstance(us, bool) else "—"


def format_perf(d: dict[str, Any]) -> str:
    """The board's /debug/perf as text. Unknown values show as —, never as 0."""
    heap = d.get("heap") if isinstance(d.get("heap"), dict) else {}
    f = d.get("frames") if isinstance(d.get("frames"), dict) else {}
    t = d.get("touch") if isinstance(d.get("touch"), dict) else {}
    up = d.get("uptime_s")
    lines = [
        f"firmware     {printable(d.get('firmware', '—'), 32)}   up {_n(up)} s   "
        f"reset {printable(d.get('reset_reason', '—'), 24)}",
        f"frames       {f.get('fps', '—')} fps over {_n(f.get('window_s'))} s "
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


def perf(host: str, port: int, token: str, as_json: bool = False, *,
         cert: str = "", tls_port: int = tls.TLS_PORT) -> bool:
    body = _get(host, port, token, "/debug/perf", MAX_JSON, cert=cert, tls_port=tls_port)
    if body is None:
        return False
    try:
        data = json.loads(body)
    except ValueError:
        data = None
    if not isinstance(data, dict):
        print("the board's answer is not the numbers expected")
        return False
    print(json.dumps(data, indent=2, ensure_ascii=True) if as_json else format_perf(data))
    return True
