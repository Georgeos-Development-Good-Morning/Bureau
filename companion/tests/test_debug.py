"""`bureau screenshot` and `bureau perf` against a fake board (the debug pages, PROTOCOL.md)."""

from __future__ import annotations

import http.server
import io
import json
import struct
import threading

import pytest

from bureau.board import BoardLink
from bureau import debug

W, H = 800, 480


def board_bmp(pixels: bytes) -> bytes:
    """What firmware/main/hub_proto.c's hub_bmp_header() writes: 16-bit RGB565, top-down."""
    n = W * H * 2
    head = b"BM" + struct.pack("<IHHI", 66 + n, 0, 0, 66)
    head += struct.pack("<IiiHHIIiiII", 40, W, -H, 1, 16, 3, n, 0, 0, 0, 0)
    head += struct.pack("<III", 0xF800, 0x07E0, 0x001F)
    assert len(head) == 66
    return head + pixels


def rgb565(r: int, g: int, b: int) -> bytes:
    return struct.pack("<H", (r >> 3) << 11 | (g >> 2) << 5 | b >> 3)


PERF = {
    "firmware": "1.2.3", "uptime_s": 3600, "reset_reason": "poweron",
    "heap": {"internal_free": 90000, "internal_min_free": 80000, "internal_largest": 60000,
             "psram_free": 5000000, "psram_min_free": 4900000},
    "frames": {"window_s": 10, "count": 25, "fps": 2.5, "refresh_avg_us": 12000, "refresh_max_us": 41000,
               "flushes": 30, "flush_avg_us": 3000, "flush_max_us": 9000, "flush_kb": 400,
               "handler_max_us_since_boot": 55000, "total_since_boot": 900},
    "touch": {"count": 4, "last_x": 400, "last_y": 240, "last_age_s": 7},
    "lvgl_stack_free": 5000, "httpd_stack_free": 3000, "lv_objects": 321, "rssi": -60,
}


@pytest.fixture()
def board():
    # Red top-left pixel, the rest blue.
    shot = board_bmp(rgb565(255, 0, 0) + rgb565(0, 0, 255) * (W * H - 1))
    seen = []
    mode = {"on": True}

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_GET(self):
            seen.append((self.path, self.headers.get("X-Bureau-Token")))
            if not mode["on"]:
                self.send_error(403, "debug pages are off (Settings > Computer)")
            elif self.headers.get("X-Bureau-Token") != "secret":
                self.send_error(401, "bad token")
            elif self.path == "/debug/screenshot":
                self.send_response(200)
                self.send_header("Content-Type", "image/bmp")
                self.send_header("Content-Length", str(len(shot)))
                self.end_headers()
                self.wfile.write(shot)
            elif self.path == "/debug/perf":
                body = json.dumps(PERF).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            else:
                self.send_error(404)

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield server.server_address[1], seen, mode
    finally:
        server.shutdown()


def test_screenshot_png(board, tmp_path, capsys):
    pytest.importorskip("PIL")
    from PIL import Image

    port, seen, _ = board
    out = tmp_path / "shot.png"
    assert debug.screenshot(BoardLink("127.0.0.1", port, token="secret"), str(out))
    assert seen == [("/debug/screenshot", "secret")]
    with Image.open(out) as im:
        assert im.size == (W, H)
        px = im.convert("RGB")
        assert px.getpixel((0, 0))[0] > 240 and px.getpixel((0, 0))[2] < 10      # red, top-left (top-down)
        assert px.getpixel((799, 479))[2] > 240 and px.getpixel((799, 479))[0] < 10
    assert "secret" not in capsys.readouterr().out


def test_screenshot_without_pillow_saves_bmp(board, tmp_path, monkeypatch, capsys):
    port, _, _ = board
    monkeypatch.setattr(debug, "bmp_to_png", lambda bmp: None)
    assert debug.screenshot(BoardLink("127.0.0.1", port, token="secret"), str(tmp_path / "shot.png"))
    assert (tmp_path / "shot.bmp").read_bytes()[:2] == b"BM"
    assert not (tmp_path / "shot.png").exists()
    assert "Pillow" in capsys.readouterr().out


def test_screenshot_bmp_name_is_kept(board, tmp_path):
    port, _, _ = board
    out = tmp_path / "raw.bmp"
    assert debug.screenshot(BoardLink("127.0.0.1", port, token="secret"), str(out))
    assert out.read_bytes()[:2] == b"BM" and len(out.read_bytes()) == 66 + W * H * 2


def test_refusals_explain_themselves(board, tmp_path, capsys):
    port, seen, mode = board
    assert not debug.screenshot(BoardLink("127.0.0.1", port, token="wrong"), str(tmp_path / "a.png"))
    assert "401" in capsys.readouterr().out
    mode["on"] = False
    assert not debug.screenshot(BoardLink("127.0.0.1", port, token="secret"), str(tmp_path / "a.png"))
    out = capsys.readouterr().out
    assert "403" in out and "Debug pages" in out and "secret" not in out
    assert not debug.perf(BoardLink("127.0.0.1", port, token="secret"))
    assert not list(tmp_path.iterdir())            # nothing was written


def test_no_token_means_no_request(board, capsys):
    port, seen, _ = board
    assert not debug.screenshot(BoardLink("127.0.0.1", port, token=""))
    assert not debug.perf(BoardLink("127.0.0.1", port, token=""))
    assert seen == [] and "bureau pair" in capsys.readouterr().out


def test_board_unreachable(capsys):
    assert not debug.perf(BoardLink("127.0.0.1", 9, token="secret"))
    assert "couldn't reach" in capsys.readouterr().out


def test_perf_text_and_json(board, capsys):
    port, _, _ = board
    assert debug.perf(BoardLink("127.0.0.1", port, token="secret"))
    out = capsys.readouterr().out
    assert "2.5 fps" in out and "12.0 ms" in out and "(400, 240)" in out and "7 s ago" in out
    assert "PSRAM" in out and "4,873.0 KiB" not in out and "lvgl 5,000 B" in out and "secret" not in out
    assert debug.perf(BoardLink("127.0.0.1", port, token="secret"), as_json=True)
    assert json.loads(capsys.readouterr().out) == PERF


def test_perf_unknown_is_a_dash_never_zero():
    text = debug.format_perf({"firmware": "1", "frames": {"fps": 0.0}, "touch": {"count": 0}})
    assert "none since boot" in text
    assert "internal RAM — free" in text and "lvgl — B" in text
    assert "avg —" in text


def test_perf_strips_control_characters():
    text = debug.format_perf({"firmware": "1.0\x1b[31m", "reset_reason": "x\ny"})
    assert "\x1b" not in text and "\n" not in text.splitlines()[0]


def test_bmp_to_png_roundtrip():
    pytest.importorskip("PIL")
    from PIL import Image

    png = debug.bmp_to_png(board_bmp(rgb565(0, 255, 0) * (W * H)))
    assert png is not None
    px = Image.open(io.BytesIO(png)).convert("RGB").getpixel((10, 10))
    assert px[1] > 240 and px[0] < 10 and px[2] < 10
    assert debug.bmp_to_png(b"not a bmp") is None
