"""Seek and volume, action results, 352 px covers, board diagnostics, uptime states."""

import asyncio
import datetime
import errno
import json
import socket
import ssl
import struct
import urllib.error
from types import SimpleNamespace

import pytest
import websockets

from bureau import app as app_mod
from bureau import art, board_info, providers
from bureau.app import Companion, action_error, clean_diag
from bureau.config import Config
from bureau.protocol import Message
from bureau.providers.base import ActionError, MediaProvider, NowPlaying, Shortcut, ShortcutRunner
from bureau.providers.common import uptime as uptime_mod
from bureau.providers.common.lights import SEARCH_S, LightConfig, Lights
from bureau.tools.mock_board import (SAMPLE_DIAG, MockBoard, check_action_result, check_lights, check_media,
                                     check_uptime)


def png(color, size=(600, 400)):
    import io

    from PIL import Image

    buf = io.BytesIO()
    Image.new("RGB", size, color).save(buf, "PNG")
    return buf.getvalue()


class SeekMedia(MediaProvider):
    capabilities = {"media"}

    def __init__(self, can_seek=True, volume=40, duration=214, fail=None, cover=None):
        self.can_seek, self.volume, self.duration, self.fail, self.cover = can_seek, volume, duration, fail, cover
        self.calls = []

    async def now_playing(self):
        return NowPlaying(playing=True, title="Song", artist="Band", position_s=10, duration_s=self.duration,
                          can_seek=self.can_seek, can_volume=self.volume is not None, volume=self.volume)

    async def control(self, command):
        self.calls.append(command)
        if self.fail:
            raise self.fail

    async def seek(self, seconds):
        self.calls.append(("seek", seconds))
        if self.fail:
            raise self.fail

    async def set_volume(self, percent):
        self.calls.append(("volume", percent))
        self.volume = percent

    async def artwork(self):
        return self.cover


class Runner(ShortcutRunner):
    capabilities = {"shortcuts"}

    def __init__(self, fail=None, delay=0.0):
        self.fail, self.delay, self.ran = fail, delay, []

    def run(self, s):
        import time

        time.sleep(self.delay)
        if self.fail:
            raise self.fail
        self.ran.append(s.id)


def companion(media=None, runner=None, **cfg):
    p = providers.load()
    p.media = media or SeekMedia()
    p.shortcuts = runner or Runner()
    return Companion(Config(**cfg), p)


async def act(c, kind, aid):
    return await c.handle(Message("action", {"kind": kind, "id": aid}))


async def primed(media=None, **kw):
    """A companion that has read the player once (as the media loop does)."""
    c = companion(media, **kw)
    await c.media_feed.read()
    return c


# ---- media payload ----------------------------------------------------------

def test_payload_seek_and_volume_fields():
    full = NowPlaying(True, "S", "A", position_s=3, duration_s=200, can_seek=True, can_volume=True, volume=62)
    assert full.to_payload() == {"playing": True, "title": "S", "artist": "A", "position_s": 3,
                                 "duration_s": 200, "can_seek": True, "can_volume": True, "volume": 62}
    # No duration: the board couldn't place a seek, so can_seek isn't claimed.
    assert "can_seek" not in NowPlaying(True, "S", can_seek=True).to_payload()
    # False / unknown flags are simply absent (old boards and new ones read that as "can't").
    plain = NowPlaying(True, "S", duration_s=100, can_seek=False).to_payload()
    assert "can_seek" not in plain and "can_volume" not in plain and "volume" not in plain
    # Volume is the computer's: known with nothing playing too, and clamped.
    assert NowPlaying(False, can_volume=True, volume=130).to_payload() == {"playing": False, "can_volume": True,
                                                                           "volume": 100}
    assert NowPlaying(False, volume=50).to_payload() == {"playing": False}     # read but can't set: not sent
    for p in (full.to_payload(), NowPlaying(False, can_volume=True, volume=0).to_payload()):
        assert check_media(p) == []


def test_mock_board_checks_media_fields():
    assert check_media({"playing": True, "title": "x", "duration_s": 10, "can_seek": True}) == []
    assert check_media({"playing": True, "title": "x", "can_seek": True})              # no duration
    assert check_media({"playing": False, "duration_s": 10, "can_seek": True})        # no track
    assert check_media({"playing": False, "can_volume": True})                          # no volume
    assert check_media({"playing": False, "can_volume": True, "volume": 101})
    assert check_media({"playing": False, "can_volume": True, "volume": 5.5})
    assert check_media({"playing": False, "can_seek": "yes"})
    assert check_media({"playing": True, "title": "x", "duration_s": 10, "can_seek": True,
                        "can_volume": True, "volume": 0}) == []


# ---- seek / volume actions ----------------------------------------------------

async def test_seek_and_volume_reach_the_provider_with_results():
    c = await primed()
    assert (await act(c, "media", "seek:120")).data == {"id": "seek:120", "kind": "media", "ok": True}
    assert (await act(c, "media", "seek:0")).data["ok"] and (await act(c, "media", "seek:214")).data["ok"]
    assert (await act(c, "media", "volume:0")).data["ok"] and (await act(c, "media", "volume:100")).data["ok"]
    assert c.p.media.calls == [("seek", 120), ("seek", 0), ("seek", 214), ("volume", 0), ("volume", 100)]
    assert c.media_feed.last is None             # a fresh media message goes out at once


@pytest.mark.parametrize("aid,error", [
    ("seek:215", "out of range"), ("seek:999999", "out of range"), ("volume:101", "out of range"),
    ("seek:-1", "unknown id"), ("seek:1.5", "unknown id"), ("seek:²", "unknown id"), ("seek:", "unknown id"),
    ("seek:1e3", "unknown id"), ("seek:0x10", "unknown id"), ("volume:50; rm", "unknown id"),
    ("seek:1234567", "unknown id"), ("seek: 5", "unknown id"), ("volume:٣", "unknown id"), ("pause", "unknown id"),
])
async def test_bad_seek_and_volume_values_are_refused(aid, error):
    c = await primed()
    r = await act(c, "media", aid)
    assert r.data == {"id": aid, "kind": "media", "ok": False, "error": error}
    assert c.p.media.calls == []
    assert check_action_result(r.data) == []


async def test_seek_and_volume_only_where_the_player_says_so():
    c = await primed(SeekMedia(can_seek=False, volume=None))
    assert (await act(c, "media", "seek:5")).data["error"] == "not supported"
    assert (await act(c, "media", "volume:5")).data["error"] == "not supported"
    c = await primed(SeekMedia(duration=None))                  # duration unknown: nowhere to seek to
    assert (await act(c, "media", "seek:5")).data["error"] == "not supported"
    c = companion()                                             # nothing read from the player yet
    assert (await act(c, "media", "seek:5")).data["error"] == "not supported"
    assert c.p.media.calls == []


async def test_default_provider_refuses_seek_and_volume():
    class Plain(MediaProvider):
        capabilities = {"media"}

        async def now_playing(self):
            return NowPlaying(True, "S", duration_s=100, can_seek=True, can_volume=True, volume=3)

        async def control(self, command):
            pass

    c = await primed(Plain())
    assert (await act(c, "media", "seek:5")).data["error"] == "not supported"
    assert (await act(c, "media", "volume:5")).data["error"] == "not supported"


async def test_media_failures_are_reported_not_raised():
    c = await primed(SeekMedia(fail=RuntimeError("Spotify got an error: secret detail")))
    r = await act(c, "media", "next")
    assert r.data == {"id": "next", "kind": "media", "ok": False, "error": "failed"}
    r = await act(c, "media", "seek:3")
    assert r.data["error"] == "failed" and "secret" not in json.dumps(r.data)
    c = await primed(SeekMedia(fail=ActionError("player refused")))
    assert (await act(c, "media", "seek:3")).data["error"] == "player refused"


# ---- action results ------------------------------------------------------------

async def test_shortcut_results_say_started_or_why_not(monkeypatch):
    sc = [Shortcut("vscode", "VS Code", "app", "code"), Shortcut("deploy", "Deploy", "command", "/srv/x --token=s3cr3t")]
    c = companion(runner=Runner(), shortcuts=sc)
    assert (await act(c, "shortcut", "vscode")).data == {"id": "vscode", "kind": "shortcut", "ok": True}
    assert (await act(c, "shortcut", "nope")).data == {"id": "nope", "kind": "shortcut", "ok": False,
                                                        "error": "unknown id"}
    # OS errors become a standard reason; the path / command line never leaves the computer.
    c = companion(runner=Runner(fail=FileNotFoundError(2, "No such file", "/srv/x --token=s3cr3t")), shortcuts=sc)
    r = await act(c, "shortcut", "deploy")
    assert r.data["error"] == "not found" and "s3cr3t" not in json.dumps(r.data)
    c = companion(runner=Runner(fail=PermissionError("denied: /srv/x")), shortcuts=sc)
    assert (await act(c, "shortcut", "deploy")).data["error"] == "permission denied"
    c = companion(runner=Runner(fail=ActionError("missing dependency")), shortcuts=sc)
    assert (await act(c, "shortcut", "deploy")).data["error"] == "missing dependency"
    # A launch that hangs: "timed out", and the connection carries on.
    monkeypatch.setattr(app_mod, "ACTION_TIMEOUT_S", 0.05)
    c = companion(runner=Runner(delay=0.3), shortcuts=sc)
    assert (await act(c, "shortcut", "vscode")).data["error"] == "timed out"


def test_action_error_reasons_are_short_and_standard():
    assert action_error(ActionError("x" * 100)) == "x" * 40
    assert action_error(ActionError("é" * 30)) == "é" * 20            # cut between characters
    assert action_error(ActionError("")) == "failed"
    assert action_error(asyncio.TimeoutError()) == "timed out"
    assert action_error(NotImplementedError()) == "not supported"
    assert action_error(ValueError("/home/me/.ssh/id_rsa")) == "failed"


async def test_light_results_and_what_gets_no_result():
    c = companion(lights=[LightConfig("desk", "Desk", "govee", ip="127.0.0.1")])
    assert (await act(c, "light", "nope:toggle")).data == {"id": "nope:toggle", "kind": "light", "ok": False,
                                                           "error": "unknown id"}
    assert (await act(c, "light", "desk:dance")).data["ok"] is False
    # A Govee light set up by device id that hasn't answered a scan yet.
    c = companion(lights=[LightConfig("tv", "TV", "govee", device="AA:BB")])
    assert (await act(c, "light", "tv:toggle")).data == {"id": "tv:toggle", "kind": "light", "ok": False,
                                                         "error": "not found"}
    assert await act(c, "alert", "a1:focus") is None                 # alerts: no result
    assert await act(c, "weird", "x") is None
    assert await c.handle(Message("action", {"kind": "shortcut", "id": ["x"]})) is None
    assert await c.handle(Message("action", {"kind": "shortcut", "id": True})) is None
    assert await act(c, "shortcut", "x" * 65) is None                # not an id this board sent
    assert (await act(c, "shortcut", "x" * 64)).data["ok"] is False


def test_mock_board_checks_action_results():
    assert check_action_result({"id": "a", "kind": "media", "ok": True}) == []
    assert check_action_result({"id": "a", "kind": "media", "ok": False, "error": "timed out"}) == []
    assert check_action_result({"id": "a", "kind": "media", "ok": True, "error": "x"})
    assert check_action_result({"id": "a", "kind": "media", "ok": False, "error": "x" * 41})
    assert check_action_result({"id": "", "kind": "media", "ok": True})
    assert check_action_result({"id": "a", "kind": "alert", "ok": True})
    assert check_action_result({"id": "a", "kind": "media", "ok": 1})


# ---- end to end over a socket ------------------------------------------------------

async def _serve(board):
    server = await websockets.serve(board.handler, "127.0.0.1", 0)
    return server, server.sockets[0].getsockname()[1]


async def _run_with(c, seconds, during=None):
    task = asyncio.create_task(c.run(once=True))
    if during:
        await during()
    await asyncio.sleep(seconds)
    task.cancel()
    try:
        await task
    except asyncio.CancelledError:
        pass


async def test_end_to_end_seek_volume_and_results(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path))
    board = MockBoard("t", quiet=True, diag=SAMPLE_DIAG)
    server, port = await _serve(board)
    media = SeekMedia(cover=png((200, 30, 30)))
    c = companion(media, shortcuts=[Shortcut("gh", "GitHub", "url", "https://github.com")],
                  host="127.0.0.1", port=port, token="t")
    c.p.shortcuts = Runner()

    async def taps():
        for _ in range(50):
            if board.ws is not None and any(m.type == "media" for m in board.received):
                break
            await asyncio.sleep(0.05)
        for aid in ("seek:100", "volume:70", "seek:9999"):
            await board.ws.send(Message("action", {"kind": "media", "id": aid}).encode())
        await board.ws.send(Message("action", {"kind": "shortcut", "id": "gh"}).encode())

    await _run_with(c, 1.5, taps)
    server.close()
    assert board.problems == []
    by_id = {r["id"]: r for r in board.results}
    assert by_id["seek:100"]["ok"] and by_id["volume:70"]["ok"] and by_id["gh"]["ok"]
    assert by_id["seek:9999"] == {"id": "seek:9999", "kind": "media", "ok": False, "error": "out of range"}
    assert ("seek", 100) in media.calls and ("volume", 70) in media.calls
    media_msgs = [m.data for m in board.received if m.type == "media"]
    assert media_msgs[0]["can_seek"] is True and media_msgs[0]["can_volume"] is True
    assert media_msgs[-1]["volume"] == 70                     # the new volume came straight back
    # The board advertised art_max 352: the cover came at the Music page's size.
    w, h = struct.unpack("<HH", board.binary[0][4:8])
    assert (w, h) == (352, 352) and len(board.binary[0]) == 8 + 352 * 352 * 2
    # Its diag was saved for `bureau board-info`.
    saved = json.loads((tmp_path / "board-diag.json").read_text())
    assert saved["heap"]["internal_free"] == 61234 and saved["rssi"] == -58 and "received_at" in saved
    assert c.last_diag["lv_objects"] == 1075


async def test_old_board_gets_the_old_cover_size():
    board = MockBoard("t", quiet=True, art_max=None)          # firmware from before art_max
    server, port = await _serve(board)
    c = companion(SeekMedia(cover=png((30, 30, 200))), host="127.0.0.1", port=port, token="t")
    await _run_with(c, 1.2)
    server.close()
    assert struct.unpack("<HH", board.binary[0][4:8]) == (200, 200) and board.problems == []


def test_cover_size_choice():
    assert art.size_for(352) == 352 and art.size_for(1000) == 352
    assert art.size_for(None) == art.size_for(240) == art.size_for(351) == 200
    assert art.size_for(True) == art.size_for("352") == art.size_for(352.0) == 200


def test_rgb565_matches_the_formula():
    from PIL import Image

    img = Image.new("RGB", (2, 2))
    px = [(255, 0, 0), (18, 52, 86), (7, 255, 250), (128, 129, 130)]
    img.putdata(px)
    frame = art._rgb565(img, 2)
    want = [((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3) for r, g, b in px]
    assert list(struct.unpack("<4H", frame[8:])) == want and frame[:8] == art.frame(2, 2, b"")[:8]


# ---- board diagnostics ------------------------------------------------------------

def test_clean_diag_keeps_only_sane_fields():
    junk = {"firmware": "0.1.0" * 20, "uptime_s": -5, "rssi": 12, "lv_objects": True, "evil": "x",
            "heap": {"internal_free": 1.5e12, "psram_free": 7000000, "extra": 1}, "reset_reason": 4}
    out = clean_diag(junk)
    assert out == {"firmware": ("0.1.0" * 20)[:32], "heap": {"psram_free": 7000000}}
    assert clean_diag(SAMPLE_DIAG) == SAMPLE_DIAG
    assert clean_diag({}) == {}


async def test_diag_without_known_fields_writes_nothing(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path))
    c = companion()
    assert await c.handle(Message("diag", {"nonsense": 1})) is None
    assert not (tmp_path / "board-diag.json").exists() and c.last_diag is None


def test_board_info_command(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path))
    assert board_info.main() == 1 and "no board diagnostics yet" in capsys.readouterr().out
    (tmp_path / "board-diag.json").write_text(json.dumps({**SAMPLE_DIAG, "received_at": 1000}))
    lines = board_info.describe(board_info.read(), now=1030)
    text = "\n".join(lines)
    assert "30 s ago" in text and "59.8 KiB" in text and "-58 dBm" in text and "poweron" in text
    assert "1075" in text and "1 h 0 min" in text
    assert "old:" in "\n".join(board_info.describe(board_info.read(), now=1000 + 3600))
    # Unknown values are "—", never 0.
    bare = "\n".join(board_info.describe({"received_at": 5}, now=5)[1:])
    assert "Wi-Fi signal:          —" in bare and "LVGL objects:          —" in bare and " 0 " not in bare
    from bureau.__main__ import main

    with pytest.raises(SystemExit) as e:
        main(["board-info"])
    assert e.value.code == 0 and "internal RAM free" in capsys.readouterr().out
    (tmp_path / "board-diag.json").write_text("not json")
    assert board_info.read() is None


# ---- uptime states ------------------------------------------------------------

def _url_error(reason):
    return urllib.error.URLError(reason)


@pytest.mark.parametrize("exc,state", [
    (urllib.error.HTTPError("u", 503, "x", None, None), "down"),
    (urllib.error.HTTPError("u", 404, "x", None, None), "down"),
    (_url_error(ConnectionRefusedError()), "down"),
    (ConnectionResetError(), "down"),
    (_url_error(ssl.SSLCertVerificationError("bad cert")), "down"),
    (_url_error(socket.gaierror(-2, "Name or service not known")), "error"),
    (_url_error(TimeoutError()), "error"),
    (TimeoutError(), "error"),
    (_url_error(OSError(errno.ENETUNREACH, "Network is unreachable")), "error"),
    (_url_error(OSError(errno.EHOSTUNREACH, "No route")), "error"),
    (ValueError("unknown url type"), "error"),
])
def test_uptime_classification(exc, state):
    assert uptime_mod.classify(exc) == state


def test_uptime_check_states(monkeypatch):
    def raises(exc):
        def urlopen(*a, **k):
            raise exc
        return urlopen

    site = uptime_mod.Site("A", "https://a.example/?key=SECRET")
    monkeypatch.setattr(uptime_mod.urllib.request, "urlopen", raises(_url_error(socket.gaierror(-2, "x"))))
    r = uptime_mod.check(site)
    assert r["state"] == "error" and r["up"] is False and r["name"] == "A"
    monkeypatch.setattr(uptime_mod.urllib.request, "urlopen", raises(_url_error(ConnectionRefusedError())))
    assert uptime_mod.check(site)["state"] == "down"
    assert check_uptime({"sites": [r]}) == []


def test_mock_board_checks_uptime():
    assert check_uptime({"sites": [{"name": "a", "up": True, "state": "up", "ms": 3}]}) == []
    assert check_uptime({"sites": [{"name": "a", "up": False}]}) == []                 # old companion
    assert check_uptime({"sites": [{"name": "a", "up": True, "state": "error"}]})
    assert check_uptime({"sites": [{"name": "a", "up": False, "state": "maybe"}]})
    assert check_uptime({"sites": [{"name": "a", "state": "up"}]})                     # `up` still required


def test_mock_board_checks_lights(monkeypatch):
    import time

    lights = Lights([LightConfig("desk", "Desk", "govee", ip="10.0.0.5"),
                     LightConfig("tv", "TV", "govee", device="AA:BB"),
                     LightConfig("bed", "Bed", "apple", on="a", off="b"),
                     LightConfig("m", "Movie", "apple", shortcut="m")], lambda _: None, control_port=9)
    assert lights.payload()["lights"][0]["link"] == "searching" and check_lights(lights.payload()) == []
    later = time.monotonic() + SEARCH_S + 1
    monkeypatch.setattr(time, "monotonic", lambda: later)
    assert lights.payload()["lights"][0]["link"] == "unreachable" and check_lights(lights.payload()) == []
    assert check_lights({"lights": [{"id": "a", "kind": "light", "on": True, "brightness": 50}]}) == []
    assert check_lights({"lights": [{"id": "a", "kind": "light", "on": None}]}) == []   # old companion
    assert check_lights({"lights": [{"id": "a", "kind": "light", "on": None, "link": "lost"}]})
    assert check_lights({"lights": [{"id": "a", "kind": "light", "on": True, "link": "unreachable"}]})
    assert check_lights({"lights": [{"id": "m", "kind": "scene", "link": "searching"}]})
    assert check_lights({"lights": [{"id": "a", "kind": "light", "on": None, "can_on_off": True}]}) == []
    assert check_lights({"lights": [{"id": "a", "kind": "light", "on": None, "can_on_off": 1}]})
    assert check_lights({"lights": [{"id": "m", "kind": "scene", "can_on_off": True}]})
    assert check_lights({"lights": [{"id": "a", "kind": "light", "on": "yes"}]})
    assert check_lights({"lights": [{"id": "a", "kind": "light", "on": True, "brightness": 0}]}) == []  # board shows 1
    assert check_lights({"lights": [{"id": "a", "kind": "light", "on": True, "brightness": -1}]})
    assert check_lights({"lights": [{"id": str(i), "kind": "scene"} for i in range(7)]})
    assert check_lights({"lights": None})


# ---- OS providers (no macOS / Windows here: the scripts and calls are checked) ----------

async def test_macos_seek_volume_scripts(monkeypatch):
    from bureau.providers import macos

    scripts = []

    async def fake(script, timeout=5.0):
        scripts.append(script)
        if "get volume settings" in script:
            return "62|~|false"
        if 'application "Spotify" is running' in script:
            return "playing|~|Song|~|Band|~|10|~|200"
        return "off"

    monkeypatch.setattr(macos, "_osascript", fake)
    m = macos.MacMedia()
    np = await m.now_playing()
    assert np.to_payload()["can_seek"] is True and np.to_payload()["volume"] == 62
    await m.seek(73)
    await m.set_volume(40)
    assert scripts[-2] == 'tell application "Spotify" to set player position to 73'
    assert scripts[-1] == "set volume output volume 40\nset volume without output muted"
    assert macos.parse_volume("62|~|true") == 0                       # muted reads as 0
    assert macos.parse_volume("missing value|~|missing value") is None
    assert macos.parse_volume("") is None and macos.parse_volume("150|~|false") == 100
    m2 = macos.MacMedia()                                              # nothing playing yet
    with pytest.raises(ActionError, match="no player"):
        await m2.seek(5)
    with pytest.raises(ActionError, match="no player"):
        await m2.control("next")


async def test_windows_seek_uses_the_session_timeline():
    from bureau.providers import windows

    class Op:
        def __init__(self, value):
            self.value = value

        def __await__(self):
            if False:
                yield
            return self.value

    calls = []
    enabled = {"on": True, "accept": True}

    class Session:
        def get_playback_info(self):
            return SimpleNamespace(controls=SimpleNamespace(is_playback_position_enabled=enabled["on"]))

        def get_timeline_properties(self):
            return SimpleNamespace(start_time=datetime.timedelta(seconds=2))

        def try_change_playback_position_async(self, ticks):
            calls.append(ticks)
            return Op(enabled["accept"])

        def try_skip_next_async(self):
            return Op(False)

    w = windows.WindowsMedia.__new__(windows.WindowsMedia)
    w._manager_cls = object
    w._manager = SimpleNamespace(get_current_session=lambda: Session())
    await w.seek(73)
    assert calls == [75 * windows.TICKS_PER_S]              # 100 ns ticks, from the timeline's start
    enabled["accept"] = False
    with pytest.raises(ActionError, match="player refused"):
        await w.seek(1)
    enabled["on"] = False
    with pytest.raises(ActionError, match="not supported"):
        await w.seek(1)
    with pytest.raises(ActionError, match="player refused"):
        await w.control("next")
    w._manager = SimpleNamespace(get_current_session=lambda: None)
    with pytest.raises(ActionError, match="no player"):
        await w.seek(1)
