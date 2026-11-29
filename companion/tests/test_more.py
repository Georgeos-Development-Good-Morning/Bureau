"""Countdowns, uptime, album art, Apple GPU and firmware upload (no real network or board)."""

import datetime
import http.server
import io
import struct
import threading

import pytest

from bureau import art, config, ota
from bureau.app import Companion
from bureau.providers import load as load_providers
from bureau.providers.base import MediaProvider, NowPlaying
from bureau.providers.common.countdowns import CountdownConfig, Countdowns, parse_ics, upcoming
from bureau.providers.common.uptime import Site, Uptime
from bureau.providers.macos.gpu import parse_ioreg

D = datetime.date
TODAY = D(2026, 11, 23)

ICS = """BEGIN:VCALENDAR\r
VERSION:2.0\r
BEGIN:VEVENT\r
SUMMARY:Client launch\\, phase 2\r
DTSTART;VALUE=DATE:20261215\r
END:VEVENT\r
BEGIN:VEVENT\r
SUMMARY:A very long title that is folded across\r
  two lines\r
DTSTART:20261124T150000Z\r
END:VEVENT\r
BEGIN:VEVENT\r
SUMMARY:Mum's birthday\r
DTSTART;VALUE=DATE:19600105\r
RRULE:FREQ=YEARLY\r
END:VEVENT\r
BEGIN:VEVENT\r
SUMMARY:Old meeting\r
DTSTART;TZID=America/Toronto:20260110T090000\r
END:VEVENT\r
BEGIN:VEVENT\r
SUMMARY:Weekly standup\r
DTSTART;TZID=America/Toronto:20250106T090000\r
RRULE:FREQ=WEEKLY;BYDAY=MO\r
END:VEVENT\r
BEGIN:VEVENT\r
SUMMARY:Cancelled thing\r
DTSTART;VALUE=DATE:20261201\r
STATUS:CANCELLED\r
END:VEVENT\r
BEGIN:VEVENT\r
SUMMARY:Today's deadline\r
DTSTART;VALUE=DATE:20261123\r
END:VEVENT\r
END:VCALENDAR\r
"""


def test_ics_events():
    events = dict(parse_ics(ICS, TODAY))
    assert events["Client launch, phase 2"] == D(2026, 12, 15)          # escaped comma
    assert "A very long title that is folded across two lines" in events   # folded line
    assert events["Mum's birthday"] == D(2027, 1, 5)                     # yearly: next one
    assert events["Today's deadline"] == TODAY
    assert "Old meeting" not in events and "Weekly standup" not in events   # in the past
    assert "Cancelled thing" not in events
    assert parse_ics("not a calendar", TODAY) == []


def test_upcoming_sorts_limits_and_counts_days():
    rows = upcoming(parse_ics(ICS, TODAY) + [("Far away", D(2028, 1, 1)), ("Today's deadline", TODAY)], TODAY, 90)
    assert [(r["title"][:12], r["days"]) for r in rows] == [
        ("Today's dead", 0), ("A very long ", 1), ("Client launc", 22), ("Mum's birthd", 43)]
    assert rows[2]["date"] == "2026-12-15"
    many = [(f"e{i}", TODAY + datetime.timedelta(days=i)) for i in range(20)]
    assert len(upcoming(many, TODAY, 90)) == 6


class FakeClock:
    """Stands in for time.monotonic, which starts near 0 at boot and so differs per machine."""

    def __init__(self, t=0.0):
        self.t = t

    def __call__(self):
        return self.t


def test_countdowns_feed_and_config(monkeypatch):
    monkeypatch.setattr(Countdowns, "_get", lambda self, url: ICS)
    clock = FakeClock()
    c = Countdowns(CountdownConfig(urls=["https://x/cal.ics"], events=[("Invoice due", D(2026, 11, 30))]),
                   clock=clock)
    titles = [e["title"] for e in c.read(TODAY)["events"]]
    assert titles[0] == "Today's deadline" and "Invoice due" in titles
    # A feed that fails keeps the last good copy.
    monkeypatch.setattr(Countdowns, "_get", lambda self, url: (_ for _ in ()).throw(OSError("offline")))
    clock.t += 31 * 60
    assert [e["title"] for e in c.read(TODAY)["events"]] == titles
    assert Countdowns(CountdownConfig()).capabilities == set()


@pytest.mark.parametrize("boot_time", [0.0, 5.0, 1799.0, 10**6])
def test_countdowns_fetch_on_first_read_whatever_the_uptime(monkeypatch, boot_time):
    # Regression: the cache started at "fetched at monotonic 0.0", so a machine
    # booted less than 30 minutes ago showed no calendar events for half an hour.
    calls = []
    monkeypatch.setattr(Countdowns, "_get", lambda self, url: calls.append(url) or ICS)
    clock = FakeClock(boot_time)
    c = Countdowns(CountdownConfig(urls=["https://x/cal.ics"]), clock=clock)
    assert "Today's deadline" in [e["title"] for e in c.read(TODAY)["events"]]
    assert calls == ["https://x/cal.ics"]
    c.read(TODAY)                       # cached: no second fetch
    clock.t += 30 * 60 + 1
    c.read(TODAY)
    assert len(calls) == 2


def test_countdowns_feeds_fail_independently_with_backoff(monkeypatch, caplog):
    secret = "https://calendar.google.com/calendar/ical/me%40x/private-abc123/basic.ics"
    good = "https://good.example/cal.ics"
    state = {"secret_ok": True, "calls": []}

    def get(self, url):
        state["calls"].append(url)
        if url == secret and not state["secret_ok"]:
            raise ValueError(f"unknown url type: {url!r}")
        return ICS if url == good else ICS.replace("Today's deadline", "Private thing")

    monkeypatch.setattr(Countdowns, "_get", get)
    clock = FakeClock()
    c = Countdowns(CountdownConfig(urls=[secret, good]), clock=clock)
    first = {e["title"] for e in c.read(TODAY)["events"]}
    assert {"Private thing", "Today's deadline"} <= first
    state["secret_ok"] = False
    clock.t += 31 * 60
    state["calls"].clear()
    with caplog.at_level("WARNING"):
        assert {e["title"] for e in c.read(TODAY)["events"]} == first   # last good copy kept
    assert "private-abc123" not in caplog.text and "calendar.google.com" in caplog.text
    clock.t += 30                       # retry is backed off: not yet
    state["calls"].clear()
    c.read(TODAY)
    assert state["calls"] == []
    clock.t += 31                       # 60 s after the failure: retried; the good feed is not due
    c.read(TODAY)
    assert state["calls"] == [secret]


class Pages(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        if self.path == "/moved":
            self.send_response(302)
            self.send_header("Location", "/ok")
            self.end_headers()
            return
        self.send_response(200 if self.path == "/ok" else 503)
        self.end_headers()
        self.wfile.write(b"hello")


def test_uptime_checks():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Pages)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_address[1]}"
    try:
        out = Uptime([Site("Good", base + "/ok"), Site("Redirects", base + "/moved"),
                      Site("Broken", base + "/error"), Site("Gone", "http://127.0.0.1:9/")]).read()
    finally:
        server.shutdown()
    assert [(s["name"], s["up"]) for s in out["sites"]] == [
        ("Good", True), ("Redirects", True), ("Broken", False), ("Gone", False)]
    assert all(isinstance(s["ms"], int) and s["ms"] >= 0 for s in out["sites"])
    # The site said no (503, connection refused): "down", not "check failed".
    assert [s["state"] for s in out["sites"]] == ["up", "up", "down", "down"]
    assert Uptime([]).capabilities == set()


def png(color, size=(40, 20)):
    from PIL import Image

    buf = io.BytesIO()
    Image.new("RGB", size, color).save(buf, "PNG")
    return buf.getvalue()


def test_art_frame_format():
    frame = art.encode(png((255, 0, 0)), size=8)
    assert frame[:2] == b"BA"
    kind, fmt, w, h = struct.unpack("<BBHH", frame[2:8])
    assert (kind, fmt, w, h) == (1, 1, 8, 8) and len(frame) == 8 + 8 * 8 * 2
    assert set(struct.unpack("<64H", frame[8:])) == {0xF800}            # pure red in RGB565
    assert struct.unpack("<H", art.encode(png((0, 255, 0)), size=4)[8:10])[0] == 0x07E0
    assert struct.unpack("<H", art.encode(png((0, 0, 255)), size=4)[8:10])[0] == 0x001F
    assert art.encode(b"not an image") is None
    assert art.clear_frame() == b"BA" + bytes([1, 1, 0, 0, 0, 0])


class FakeMedia(MediaProvider):
    def __init__(self):
        self.cover = png((0, 0, 255))
        self.asked = 0

    capabilities = {"media"}

    async def now_playing(self):
        return NowPlaying(playing=True, title="Song", artist="Band")

    async def control(self, command):
        pass

    async def artwork(self):
        self.asked += 1
        return self.cover


async def test_art_is_sent_once_per_track(monkeypatch):
    monkeypatch.setenv("BUREAU_TOKEN", "t")
    p = load_providers()
    p.media = FakeMedia()
    c = Companion(config.Config(), p)
    assert "media.art" in c.capabilities
    first = await c.art_frame({"title": "Song", "artist": "Band"})
    assert first[:2] == b"BA" and len(first) == 8 + 200 * 200 * 2
    assert await c.art_frame({"title": "Song", "artist": "Band"}) is None      # same track: nothing
    p.media.cover = None
    assert await c.art_frame({"title": "Other", "artist": "Band"}) == art.clear_frame()
    assert await c.art_frame({"playing": False}) == art.clear_frame()           # stopped
    assert p.media.asked == 2


IOREG = '''+-o AGXAcceleratorG13G  <class AGXAcceleratorG13G, id 0x100000456, registered, matched, active>
    {
      "IOClass" = "AGXAcceleratorG13G"
      "PerformanceStatistics" = {"In use system memory (driver)"=0,"Alloc system memory"=4683415552,"Tiler Utilization %"=9,"recoveryCount"=0,"Renderer Utilization %"=9,"Device Utilization %"=37,"SplitSceneCount"=0,"In use system memory"=1062109184}
    }
'''


def test_apple_gpu():
    assert parse_ioreg(IOREG) == {"load": 37.0, "vram_used_mb": 1012, "vram_total_mb": None, "temp": None}
    assert parse_ioreg("") is None
    assert parse_ioreg('"Device Utilization %"=5')["vram_used_mb"] is None


def test_firmware_upload(tmp_path, capsys):
    got = {}

    class Board(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_POST(self):
            body = self.rfile.read(int(self.headers["Content-Length"]))
            ok = self.headers.get("X-Bureau-Token") == "secret"
            got.update(path=self.path, size=len(body), force=self.headers.get("X-Bureau-Force"))
            self.send_response(200 if ok else 401)
            self.end_headers()
            self.wfile.write(b"updated, restarting" if ok else b"bad token")

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Board)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    port = server.server_address[1]
    good = tmp_path / "bureau.bin"
    good.write_bytes(bytes([0xE9]) + b"x" * 5000)
    bad = tmp_path / "notes.txt"
    bad.write_bytes(b"hello")
    try:
        assert ota.send_update("127.0.0.1", port, "secret", str(good))
        assert got == {"path": "/update", "size": 5001, "force": None}
        assert ota.send_update("127.0.0.1", port, "secret", str(good), force=True)
        assert got["force"] == "1"
        assert not ota.send_update("127.0.0.1", port, "wrong", str(good))      # board says no
        assert not ota.send_update("127.0.0.1", port, "secret", str(bad))      # not firmware
        assert not ota.send_update("127.0.0.1", port, "secret", str(tmp_path / "missing.bin"))
        assert not ota.send_update("127.0.0.1", port, "", str(good))
    finally:
        server.shutdown()
    assert "bad token" in capsys.readouterr().out


def test_config_sections(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_TOKEN", "t")
    path = tmp_path / "config.toml"
    path.write_text('[countdowns]\nurls = ["https://x/a.ics"]\ndays = 30\n'
                    '[[countdowns.events]]\ntitle = "Launch"\ndate = 2026-12-15\n'
                    '[[countdowns.events]]\ntitle = "Text date"\ndate = "2026-12-20"\n'
                    '[[countdowns.events]]\ntitle = "No date"\n'
                    '[[sites]]\nname = "Client A"\nurl = "https://example.com"\n'
                    '[[sites]]\nurl = "https://b.example"\n', encoding="utf-8")
    cfg = config.load(path)
    assert cfg.countdowns == CountdownConfig(urls=["https://x/a.ics"], days=30,
                                             events=[("Launch", D(2026, 12, 15)), ("Text date", D(2026, 12, 20))])
    assert cfg.sites == [Site("Client A", "https://example.com"), Site("https://b.example", "https://b.example")]
    caps = Companion(cfg, load_providers()).capabilities
    assert {"countdowns", "uptime"} <= caps
