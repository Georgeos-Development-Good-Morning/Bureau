"""Regression tests for the robustness / security / accuracy audit, and the media `accent` field."""

import asyncio
import colorsys
import io
import logging
import threading
import time
from types import SimpleNamespace

import pytest
import websockets

from bureau import art, config, providers, redact
from bureau.app import Companion
from bureau.config import Config
from bureau.feeds import PolledFeed, Poller
from bureau.protocol import Message
from bureau.providers.base import ActionError, MediaProvider, NowPlaying, Shortcut, ShortcutRunner, StatsProvider
from bureau.providers.common import shortcuts as shortcuts_mod
from bureau.providers.common import stats as stats_mod
from bureau.providers.common.github import Github, GithubConfig
from bureau.providers.common.lights import LightConfig, Lights
from bureau.providers.common.net import Backoff, http_get
from bureau.providers.common.transit_stm import StmTransit, Stop, TransitConfig
from bureau.tools.mock_board import MockBoard, check_media


class Clock:
    def __init__(self, t=0.0):
        self.t = t

    def __call__(self):
        return self.t


def png(color, size=(64, 64), patch=None):
    from PIL import Image, ImageDraw

    img = Image.new("RGB", size, color)
    if patch:
        box, fill = patch
        ImageDraw.Draw(img).rectangle(box, fill=fill)
    buf = io.BytesIO()
    img.save(buf, "PNG")
    return buf.getvalue()


# ---- accent ----------------------------------------------------------------

def _rgb(hex_):
    return tuple(int(hex_[i:i + 2], 16) for i in (1, 3, 5))


@pytest.mark.parametrize("colour", [(255, 0, 0), (29, 185, 84), (0, 0, 255), (20, 10, 60), (120, 60, 10)])
def test_accent_is_vivid_and_readable_on_black(colour):
    a = art.accent(png(colour))
    assert a is not None and len(a) == 7 and a[0] == "#" and a == a.upper()
    rgb = _rgb(a)
    assert art.contrast(rgb, (0x12, 0x12, 0x12)) >= 3.0
    assert colorsys.rgb_to_hsv(*(c / 255 for c in rgb))[1] >= 0.30
    # Same hue family as the cover.
    h_in = colorsys.rgb_to_hsv(*(c / 255 for c in colour))[0]
    h_out = colorsys.rgb_to_hsv(*(c / 255 for c in rgb))[0]
    assert min(abs(h_in - h_out), 1 - abs(h_in - h_out)) < 0.05


@pytest.mark.parametrize("colour", [(0, 0, 0), (255, 255, 255), (128, 128, 128), (18, 18, 18),
                                    (250, 240, 200)])
def test_no_accent_for_grey_black_white_or_pale_covers(colour):
    assert art.accent(png(colour)) is None


def test_accent_picks_the_vivid_part_and_ignores_specks():
    # Mostly black with an orange quarter: orange wins.
    a = art.accent(png((10, 10, 10), (100, 100), ((0, 0, 49, 49), (255, 120, 0))))
    r, g, b = _rgb(a)
    assert r > 200 and 60 < g < 160 and b < 60
    # A 1% speck of colour isn't enough to call it the cover's colour.
    assert art.accent(png((10, 10, 10), (100, 100), ((0, 0, 9, 9), (255, 0, 0)))) is None


def test_accent_survives_junk_and_bombs():
    assert art.accent(b"not an image") is None
    assert art.process(b"") == (None, None)
    from PIL import Image

    buf = io.BytesIO()
    Image.new("1", (6000, 6000)).save(buf, "PNG")      # tiny file, 36 MP when decoded
    assert art.process(buf.getvalue()) == (None, None)


def test_process_gives_the_same_frame_as_encode():
    cover = png((255, 0, 0))
    frame, accent = art.process(cover, size=8)
    assert frame == art.encode(cover, size=8) and accent == "#FF0000"


def test_mock_board_validates_accent():
    assert check_media({"playing": True, "title": "x", "accent": "#1EBF57"}) == []
    assert check_media({"playing": True, "title": "x", "accent": "#1ebf57"}) == []
    assert check_media({"playing": False}) == []
    assert check_media({"playing": True, "title": "x", "accent": "green"})
    assert check_media({"playing": True, "title": "x", "accent": "#1EBF5"})
    assert check_media({"playing": True, "title": "x", "accent": 0x1EBF57})
    assert check_media({"playing": False, "accent": "#1EBF57"})        # no track, no accent


# ---- end to end with the mock board ----------------------------------------

class FakeMedia(MediaProvider):
    capabilities = {"media"}

    def __init__(self, cover, title="Song", fail_control=False):
        self.cover, self.title, self.fail_control = cover, title, fail_control
        self.controls = []

    async def now_playing(self):
        return NowPlaying(playing=True, title=self.title, artist="Band", app="Spotify")

    async def control(self, command):
        self.controls.append(command)
        if self.fail_control:
            raise RuntimeError("Music got an error: Can't get current track")

    async def artwork(self):
        return self.cover


async def _serve(board):
    server = await websockets.serve(board.handler, "127.0.0.1", 0)
    return server, server.sockets[0].getsockname()[1]


async def _run_for(companion, seconds):
    task = asyncio.create_task(companion.run(once=True))
    await asyncio.sleep(seconds)
    done = task.done()
    task.cancel()
    try:
        await task
    except asyncio.CancelledError:
        pass
    return done


async def test_media_accent_reaches_the_board(monkeypatch):
    board = MockBoard("t", quiet=True)
    server, port = await _serve(board)
    p = providers.load()
    p.media = FakeMedia(png((29, 185, 84)))
    c = Companion(Config(host="127.0.0.1", port=port, token="t"), p)
    await _run_for(c, 1.5)
    server.close()
    media = [m.data for m in board.received if m.type == "media"]
    assert media and media[0]["title"] == "Song"
    assert media[0]["accent"] == "#1EBF57" and board.accent == "#1EBF57"
    assert len(media) == 1                       # one message per track, accent included
    assert board.binary and board.binary[0][:2] == b"BA"
    assert board.problems == []


async def test_no_accent_field_for_a_grey_cover():
    board = MockBoard("t", quiet=True)
    server, port = await _serve(board)
    p = providers.load()
    p.media = FakeMedia(png((128, 128, 128)))
    await _run_for(Companion(Config(host="127.0.0.1", port=port, token="t"), p), 1.5)
    server.close()
    media = [m.data for m in board.received if m.type == "media"]
    assert media and "accent" not in media[0] and board.problems == []


async def test_media_is_resent_after_a_reconnect():
    # Regression: _last_media survived reconnects, so a board that restarted
    # mid-song never got the now-playing message again.
    p = providers.load()
    p.media = FakeMedia(None)
    c = None
    for _ in range(2):
        board = MockBoard("t", quiet=True)
        server, port = await _serve(board)
        if c is None:
            c = Companion(Config(host="127.0.0.1", port=port, token="t"), p)
        c.link.port = port
        await _run_for(c, 1.3)
        server.close()
        assert [m.data["title"] for m in board.received if m.type == "media"] == ["Song"]


class BrokenStats(StatsProvider):
    capabilities = {"stats.gpu"}

    def read(self):
        raise RuntimeError("driver went away")


class SlowStats(StatsProvider):
    capabilities = {"stats.gpu"}

    def read(self):
        time.sleep(3)
        return {"gpu": {"load": 1.0}}


@pytest.mark.parametrize("bad", [BrokenStats, SlowStats])
async def test_heartbeat_survives_a_broken_or_slow_stats_source(bad):
    board = MockBoard("t", quiet=True)
    server, port = await _serve(board)
    p = providers.load()
    p.stats.append(bad())
    await _run_for(Companion(Config(host="127.0.0.1", port=port, token="t"), p), 2.6)
    server.close()
    stats = [m.data for m in board.received if m.type == "stats"]
    assert len(stats) >= 2                        # still about one a second
    assert "cpu" in stats[-1]                     # the healthy source still reports


async def test_failing_and_hanging_integrations_dont_block_or_disconnect():
    release = threading.Event()

    def hang():
        release.wait(10)
        return {}

    def boom():
        raise KeyError("bug in a provider")

    board = MockBoard("t", quiet=True)
    server, port = await _serve(board)
    p = providers.load()
    p.media = FakeMedia(None)
    c = Companion(Config(host="127.0.0.1", port=port, token="t"), p)
    # Two integrations that are switched on (they have their capability) and broken.
    c.feeds += [PolledFeed("transit", 60.0, SimpleNamespace(capabilities={"transit"}, read=hang), timeout=0.3),
                PolledFeed("github", 300.0, SimpleNamespace(capabilities={"github"}, read=boom), timeout=0.3)]
    assert {"transit", "github"} <= c.capabilities and len(c.active_feeds()) == 4
    finished = await _run_for(c, 2.5)
    release.set()
    server.close()
    assert not finished                           # still connected: nothing escaped the session
    types = [m.type for m in board.received]
    assert types.count("stats") >= 2 and "media" in types
    assert "transit" not in types and "github" not in types


async def test_failed_media_action_keeps_the_connection():
    # Regression: a RuntimeError from osascript in a play/pause tap escaped the
    # TaskGroup and, not being a connection error, crashed the companion.
    board = MockBoard("t", quiet=True, tap_every=0.3)
    server, port = await _serve(board)
    p = providers.load()
    p.media = FakeMedia(None, fail_control=True)
    finished = await _run_for(Companion(Config(host="127.0.0.1", port=port, token="t"), p), 2.0)
    server.close()
    assert p.media.controls and not finished
    assert [m.type for m in board.received].count("stats") >= 2


async def test_session_crash_reconnects_instead_of_exiting(monkeypatch):
    calls = []

    async def bad_session(self, ws):
        calls.append(1)
        raise ValueError("unexpected")

    monkeypatch.setattr(Companion, "session", bad_session)
    board = MockBoard("t", quiet=True)
    server, port = await _serve(board)
    c = Companion(Config(host="127.0.0.1", port=port, token="t"), providers.load())
    await asyncio.wait_for(c.run(once=True), 5)     # returns, doesn't raise
    server.close()
    assert calls == [1]


async def test_poller_never_runs_two_reads_at_once():
    running, peak, release = [0], [0], threading.Event()

    def read():
        running[0] += 1
        peak[0] = max(peak[0], running[0])
        release.wait(5)
        running[0] -= 1
        return "ok"

    poller = Poller("x", read, 0.05)
    for _ in range(3):
        with pytest.raises(TimeoutError):
            await poller.poll()
    release.set()
    assert await poller.poll() == "ok" and peak[0] == 1


# ---- actions: the board can only name configured things ----------------------

class Recorder(ShortcutRunner):
    capabilities = {"shortcuts"}

    def __init__(self):
        self.ran = []

    def run(self, s):
        self.ran.append(s.id)


@pytest.mark.parametrize("data", [
    {"kind": "shortcut", "id": "vscode; rm -rf ~"},
    {"kind": "shortcut", "id": "$(touch /tmp/x)"},
    {"kind": "shortcut", "id": ["vscode"]},
    {"kind": ["shortcut"], "id": "vscode"},
    {"kind": "shortcut"},
    {"kind": "media", "id": "do shell script \"x\""},
    {"kind": "light", "id": "desk:bri:²"},
    {"kind": "light", "id": "desk:bri:" + "9" * 5000},
    {"kind": "nope", "id": "x" * 10000},
])
async def test_untrusted_actions_do_nothing(data):
    p = providers.load()
    rec = Recorder()
    p.shortcuts = rec
    media = FakeMedia(None)
    p.media = media
    c = Companion(Config(shortcuts=[Shortcut("vscode", "VS Code", "command", "code --new-window")],
                         lights=[LightConfig("desk", "Desk", "govee", ip="127.0.0.1")]), p)
    await c.handle(Message("action", data))     # must not raise
    assert rec.ran == [] and media.controls == []
    await c.handle(Message("action", {"kind": "shortcut", "id": "vscode"}))
    await c.handle(Message("action", {"kind": "media", "id": "next"}))
    assert rec.ran == ["vscode"] and media.controls == ["next"]


def test_light_brightness_with_unicode_digits_is_ignored():
    # Regression: "²".isdigit() is True but int("²") raises ValueError.
    lights = Lights([LightConfig("desk", "Desk", "govee", ip="127.0.0.1")], control_port=9)
    assert lights.handle("desk:bri:²") == "failed"
    assert lights.handle("desk:bri:٣") == "failed"
    assert lights.payload()["lights"][0]["on"] is None
    assert lights.handle("desk:bri:40") is None


def test_command_shortcut_never_uses_a_shell(monkeypatch):
    seen = []
    monkeypatch.setattr(shortcuts_mod.subprocess, "Popen", lambda *a, **k: seen.append((a, k)))
    from bureau.providers.linux import LinuxShortcuts
    from bureau.providers.windows import WindowsShortcuts

    LinuxShortcuts().run(Shortcut("x", "x", "command", 'notify-send "Hello world" ; rm -rf ~'))
    assert seen[-1] == ((["notify-send", "Hello world", ";", "rm", "-rf", "~"],), {})
    # Windows: the line goes to CreateProcess as-is (no cmd.exe), quoted paths intact.
    WindowsShortcuts().run(Shortcut("x", "x", "command", '"C:\\Program Files\\App\\app.exe" --x'))
    assert seen[-1] == (('"C:\\Program Files\\App\\app.exe" --x',), {})
    with pytest.raises(ActionError, match="not configured"):        # nothing to run: reported, no crash
        LinuxShortcuts().run(Shortcut("x", "x", "command", "   "))
    assert len(seen) == 2


def test_windows_app_fallback_refuses_cmd_metacharacters(monkeypatch):
    from bureau.providers import windows

    def nope(target):
        raise OSError("not found")

    monkeypatch.setattr(windows.os, "startfile", nope, raising=False)
    seen = []
    monkeypatch.setattr(windows.subprocess, "Popen", lambda *a, **k: seen.append(a))
    with pytest.raises(ActionError):      # refused, and the board is told it failed
        windows.WindowsShortcuts().open_app("spotify: & calc.exe")
    assert seen == []
    windows.WindowsShortcuts().open_app("spotify:")
    cmd = windows.os.path.join(windows.os.environ.get("SystemRoot", r"C:\Windows"), "System32", "cmd.exe")
    assert seen == [([cmd, "/c", "start", "", "spotify:"],)]


def test_windows_key_shortcuts_use_native_sendinput_without_pynput(monkeypatch):
    import ctypes
    from bureau.providers import windows

    assert ctypes.sizeof(windows._INPUT) == (40 if ctypes.sizeof(ctypes.c_void_p) == 8 else 28)
    assert windows.parse_windows_combo("ctrl+shift+m") == [0x11, 0x10, 0x4D]
    assert windows.parse_windows_combo("Win + Left") == [0x5B, 0x25]
    assert windows.parse_windows_combo("alt+f4") == [0x12, 0x73]
    assert windows.parse_windows_combo("ctrl+0") == [0x11, 0x30]
    assert windows.parse_windows_combo("media_play_pause") == [0xB3]
    assert windows.parse_windows_combo("ctrl+plus", vk_scan=lambda ch: 0x01BB if ch == "+" else -1) == [0x11, 0xBB]
    for bad in ("", "   ", "ctrl+", "+a", "ctrl+unknown_key"):
        with pytest.raises(ActionError, match="not configured"):
            windows.parse_windows_combo(bad, vk_scan=lambda _: -1)
    with pytest.raises(ActionError, match="not configured"):
        windows.parse_windows_combo("ctrl+§", vk_scan=lambda _: -1)

    sent_calls = []

    class FakeUser32:
        def __init__(self, fail=False):
            def send_input(count, events, size):
                items = [(events[i].type, events[i].ki.wVk, events[i].ki.dwFlags) for i in range(count)]
                sent_calls.append((count, size, items))
                return 0 if fail else count

            self.SendInput = send_input

    monkeypatch.setattr(windows.ctypes, "WinDLL", lambda name, **kw: FakeUser32(), raising=False)
    windows.WindowsShortcuts().run(Shortcut("mute", "Mute", "keys", "win+m"))
    count, size, items = sent_calls[0]
    assert count == 4 and size == ctypes.sizeof(windows._INPUT)
    assert items == [
        (windows.INPUT_KEYBOARD, 0x5B, windows.KEYEVENTF_EXTENDEDKEY),
        (windows.INPUT_KEYBOARD, 0x4D, 0),
        (windows.INPUT_KEYBOARD, 0x4D, windows.KEYEVENTF_KEYUP),
        (windows.INPUT_KEYBOARD, 0x5B, windows.KEYEVENTF_KEYUP | windows.KEYEVENTF_EXTENDEDKEY),
    ]

    monkeypatch.setattr(windows.ctypes, "WinDLL", lambda name, **kw: FakeUser32(fail=True), raising=False)
    with pytest.raises(ActionError, match="permission denied"):
        windows.send_keys_windows([0x11, 0x4D])


# ---- stats: unknown is null, never 0 ------------------------------------------

def test_plausible_temp():
    assert stats_mod.plausible_temp(0) is None
    assert stats_mod.plausible_temp(0.0) is None
    assert stats_mod.plausible_temp(-273) is None
    assert stats_mod.plausible_temp(255) is None
    assert stats_mod.plausible_temp(float("nan")) is None
    assert stats_mod.plausible_temp(None) is None
    assert stats_mod.plausible_temp(54.26) == 54.3


def test_stats_without_network_interface_or_with_a_failing_call(monkeypatch):
    # Regression: psutil.net_io_counters() returns None with no NIC, which used
    # to raise AttributeError every second and end the session.
    monkeypatch.setattr(stats_mod.psutil, "net_io_counters", lambda: None)
    s = stats_mod.PsutilStats()
    out = s.read()
    assert out["net"] == {"up_kbps": None, "down_kbps": None}

    def broken(path):
        raise PermissionError("no access")

    monkeypatch.setattr(stats_mod.psutil, "disk_usage", broken)
    out = s.read()
    assert out["disk"] == {"used_gb": None, "total_gb": None}
    assert out["cpu"]["load"] is not None and out["ram"]["total_mb"] > 0


def test_cpu_temp_placeholder_zero_is_null(monkeypatch):
    sensor = SimpleNamespace(current=0.0)
    monkeypatch.setattr(stats_mod.psutil, "sensors_temperatures", lambda: {"acpitz": [sensor]}, raising=False)
    assert stats_mod.PsutilStats().read()["cpu"]["temp"] is None


def test_nvidia_partial_readings(monkeypatch):
    from bureau.providers.common.gpu_nvidia import NvidiaGpu

    class NV:
        NVML_TEMPERATURE_GPU = 0

        def nvmlDeviceGetUtilizationRates(self, h):
            return SimpleNamespace(gpu=37)

        def nvmlDeviceGetMemoryInfo(self, h):
            return SimpleNamespace(used=2**30, total=8 * 2**30)

        def nvmlDeviceGetTemperature(self, h, kind):
            raise RuntimeError("NVML_ERROR_NOT_SUPPORTED")

    g = NvidiaGpu()
    g._nv, g._handle = NV(), object()
    assert g.read() == {"gpu": {"load": 37.0, "vram_used_mb": 1024, "vram_total_mb": 8192, "temp": None}}


# ---- integrations: caching and backoff ------------------------------------------

def test_backoff():
    clock = Clock(5.0)
    b = Backoff(300, 60, 900, clock)
    assert b.ready()                        # due straight away, whatever the clock says
    assert [b.failure() for _ in range(6)] == [60, 120, 240, 480, 900, 900]
    assert not b.ready()
    clock.t += 900
    assert b.ready()
    b.success()
    assert not b.ready() and b.failures == 0
    clock.t += 300
    assert b.ready()


def test_github_keeps_last_good_parts_and_rejects_odd_repos(monkeypatch, caplog):
    up = {"ok": True}

    def call(self, path, body=None):
        if not up["ok"]:
            raise OSError("rate limited")
        if path == "/graphql":
            return {"data": {"viewer": {"login": "octo", "contributionsCollection": {
                "contributionCalendar": {"totalContributions": 3, "weeks": []}}}}}
        if path.startswith("/search"):
            return {"total_count": 2}
        return {"workflow_runs": [{"status": "completed", "conclusion": "success"}]}

    monkeypatch.setattr(Github, "_call", call)
    clock = Clock()
    with caplog.at_level("WARNING"):
        g = Github(GithubConfig(token="t", repos=["me/app", "../../user", "me/app/extra", "a/.."]), clock)
    assert g.repos == ["me/app"] and "../../user" in caplog.text
    first = g.read()
    up["ok"] = False
    clock.t += 600
    assert g.read() == first                  # an hour of grace
    clock.t += 3600
    assert g.read() == {"ci": [{"repo": "app", "status": "unknown"}]}


def test_transit_keeps_status_through_a_blip_and_backs_off(monkeypatch):
    now = [1_800_000_000.0]
    monkeypatch.setattr("time.time", lambda: now[0])
    calls, up = [], {"ok": True}

    def get(self, url):
        calls.append(url)
        if not up["ok"]:
            raise OSError("down")
        return (b'{"alerts": [{"informed_entities": [{"route_short_name": "1"}], '
                b'"description_texts": [{"language": "en", "text": "Normal metro service"}]}]}')

    monkeypatch.setattr(StmTransit, "_get", get)
    clock = Clock()
    t = StmTransit(TransitConfig(api_key="k"), clock)
    assert t.read()["lines"][0]["status"] == "normal"
    up["ok"] = False
    for step in (301, 60, 30):
        now[0] += step
        clock.t += step
        assert t.read()["lines"][0]["status"] == "normal"     # last good copy
    assert len(calls) == 3                    # ok, failed, retried after 60 s; then backed off to 120 s
    now[0] += 31 * 60
    clock.t += 31 * 60
    assert "lines" not in t.read()            # too old now


def test_transit_cached_departures_count_down(monkeypatch):
    from google.transit import gtfs_realtime_pb2

    now = [1_800_000_000.0]
    monkeypatch.setattr("time.time", lambda: now[0])
    feed = gtfs_realtime_pb2.FeedMessage()
    feed.header.gtfs_realtime_version = "2.0"
    e = feed.entity.add(id="1")
    e.trip_update.trip.route_id = "24"
    stu = e.trip_update.stop_time_update.add(stop_id="52552")
    stu.departure.time = int(now[0]) + 5 * 60
    data, up = feed.SerializeToString(), {"ok": True}

    def get(self, url):
        if not up["ok"]:
            raise OSError("down")
        return data

    monkeypatch.setattr(StmTransit, "_get", get)
    clock = Clock()
    t = StmTransit(TransitConfig(api_key="k", metro=False, stops=[Stop("52552", "24", "Home")]), clock)
    assert t.read()["departures"][0]["minutes"] == [5]
    up["ok"] = False
    now[0] += 120
    clock.t += 120
    assert t.read()["departures"][0]["minutes"] == [3]
    now[0] += 120
    clock.t += 120
    assert "departures" not in t.read()


# ---- secrets never reach logs or doctor output -----------------------------------

def test_redact_url():
    assert redact.redact_url("https://calendar.google.com/calendar/ical/x/private-abc/basic.ics") \
        == "https://calendar.google.com/…"
    assert redact.redact_url("https://user:pw@example.com:8443/?k=1") == "https://example.com:8443/…"
    assert redact.redact_url("https://example.com") == "https://example.com"
    assert redact.redact_url("garbage") == "<url>"


def test_secret_filter_scrubs_third_party_logs():
    stream = io.StringIO()
    handler = logging.StreamHandler(stream)
    handler.addFilter(redact.SecretFilter(["SUPERSECRETTOKEN", "abc"]))
    lg = logging.getLogger("some.library")
    lg.addHandler(handler)
    lg.setLevel(logging.DEBUG)
    try:
        lg.debug("> TEXT %r", '{"token":"SUPERSECRETTOKEN"}')
    finally:
        lg.removeHandler(handler)
    assert "SUPERSECRET" not in stream.getvalue() and "***" in stream.getvalue()


def test_doctor_masks_secrets(tmp_path, monkeypatch, capsys):
    from bureau import __main__ as cli

    feed = "http://127.0.0.1:9/calendar/ical/private-xyz789/basic.ics"
    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path))
    monkeypatch.setenv("BUREAU_TOKEN", "board-token-1234")
    monkeypatch.setenv("BUREAU_GITHUB_TOKEN", "ghp_secretsecret")
    monkeypatch.setattr(Github, "_call", lambda self, path, body=None: (_ for _ in ()).throw(OSError("offline")))
    (tmp_path / "config.toml").write_text(f'[github]\n[countdowns]\nurls = ["{feed}"]\n', encoding="utf-8")
    cli.main(["-v", "doctor"])
    out = capsys.readouterr()
    text = out.out + out.err
    for secret in ("board-token-1234", "ghp_secretsecret", "private-xyz789"):
        assert secret not in text
    assert "board token    set (16 chars), from $BUREAU_TOKEN" in text
    assert "calendar feed 1: http://127.0.0.1:9/…" in text
    assert logging.getLogger("websockets").getEffectiveLevel() >= logging.INFO


def test_init_config_is_private(tmp_path):
    import os
    import stat

    path = config.write_example(tmp_path / "config.toml")
    if os.name == "posix":
        assert stat.S_IMODE(path.stat().st_mode) == 0o600


def test_world_readable_config_with_feeds_warns(tmp_path, monkeypatch, caplog):
    import os

    if os.name != "posix":
        pytest.skip("POSIX permissions")
    monkeypatch.setenv("BUREAU_TOKEN", "t")
    path = tmp_path / "config.toml"
    path.write_text('[countdowns]\nurls = ["https://x/secret.ics"]\n', encoding="utf-8")
    path.chmod(0o644)
    with caplog.at_level("WARNING"):
        config.load(path)
    assert "chmod 600" in caplog.text and "secret.ics" not in caplog.text


def test_http_get_refuses_schemes_other_than_http_and_https(tmp_path):
    # urllib would happily read file:// (or ftp:); a fetch must never do that.
    secret = tmp_path / "secret.txt"
    secret.write_text("nope")
    for url in (secret.as_uri(), "ftp://example.invalid/x", "relative/path"):
        with pytest.raises(ValueError, match="HTTP or HTTPS"):
            http_get(url, timeout=1)
