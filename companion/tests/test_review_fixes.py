"""Regression tests for the 2026-11-28 review of the companion."""

import asyncio
import contextlib
import io
import json
import logging
import os
import socket

import pytest

from bureau import app as app_mod
from bureau import art, claude_setup, config, providers, redact
from bureau.app import AuthError, Companion
from bureau.config import Config
from bureau.protocol import Message
from bureau.providers.base import MediaProvider, NowPlaying, StatsProvider
from bureau.providers.common.github import Github, GithubConfig, parse_contributions
from bureau.providers.common.lights import LightConfig, Lights, parse_govee_status


# ---- lights: the listener survives -----------------------------------------------------------

class ScriptedSocket:
    """recvfrom() follows a script; when it runs out the listener is told to stop."""

    def __init__(self, lights, script):
        self.lights, self.script = lights, list(script)

    def recvfrom(self, n):
        if not self.script:
            self.lights._stop.set()
            raise socket.timeout()
        step = self.script.pop(0)
        if isinstance(step, BaseException):
            raise step
        return step, ("10.0.0.5", 4002)


def test_listener_survives_connection_reset_and_bad_packets():
    lights = Lights([LightConfig("desk", "Desk", "govee", ip="10.0.0.5")])
    good = b'{"msg":{"cmd":"devStatus","data":{"onOff":1,"brightness":55}}}'
    lights._sock = ScriptedSocket(lights, [ConnectionResetError(10054, "reset"),
                                           b'{"msg":{"cmd":"devStatus","data":{"onOff":1,"brightness":Infinity}}}',
                                           good])
    lights._listen()                                     # returns only when the script is over
    assert lights._state["desk"]["brightness"] == 55     # the packet after the reset still arrived


def test_listener_survives_a_handler_bug():
    lights = Lights([LightConfig("desk", "Desk", "govee", ip="10.0.0.5")])
    calls = []

    def boom(raw, ip):
        calls.append(raw)
        raise RuntimeError("boom")

    lights._received = boom
    lights._sock = ScriptedSocket(lights, [b"x", b"y"])
    lights._listen()
    assert calls == [b"x", b"y"]                         # kept listening after the first failure


@pytest.mark.parametrize("brightness", ["Infinity", "-Infinity", "NaN", "1e999"])
def test_govee_status_rejects_non_finite_numbers(brightness):
    raw = ('{"msg":{"cmd":"devStatus","data":{"onOff":1,"brightness":%s}}}' % brightness).encode()
    assert parse_govee_status(raw) is None


# ---- lights: failures are reported -----------------------------------------------------------

def test_failed_send_is_not_ok(monkeypatch):
    lights = Lights([LightConfig("desk", "Desk", "govee", ip="10.0.0.5")])
    monkeypatch.setattr(lights, "_sendto", lambda *a, **k: False)
    assert lights.handle("desk:toggle") is False
    assert lights.handle("desk:bri:50") is False


def test_failed_apple_shortcut_is_not_ok():
    def missing(name):
        raise FileNotFoundError("shortcuts")

    lights = Lights([LightConfig("bed", "Bed", "apple", on="a", off="b"),
                     LightConfig("movie", "Movie", "apple", shortcut="m")], missing)
    assert lights.handle("bed:on") is False
    assert lights.handle("movie:run") is False


async def test_failed_light_action_reports_failure(monkeypatch):
    c = Companion(Config(), providers.load())
    c.lights = Lights([LightConfig("desk", "Desk", "govee", ip="10.0.0.5")])
    monkeypatch.setattr(c.lights, "_sendto", lambda *a, **k: False)
    reply = await c.handle(Message("action", {"kind": "light", "id": "desk:toggle"}))
    assert reply.data["ok"] is False and reply.data["error"] == "failed"


# ---- github: unknown is not zero ---------------------------------------------------------------

@pytest.mark.parametrize("junk", [None, {}, {"data": None}, {"data": {"viewer": None}},
                                  {"errors": [{"message": "rate limited"}], "data": None},
                                  {"data": {"viewer": {"login": "x"}}}])
def test_contributions_without_a_calendar_raise(junk):
    with pytest.raises(ValueError):
        parse_contributions(junk)


def test_github_error_bodies_leave_parts_out(monkeypatch):
    def fake_call(self, path, body=None):
        if path == "/graphql":
            return {"errors": [{"message": "SAML enforcement"}]}
        return {"message": "API rate limit exceeded"}      # a search reply without total_count

    monkeypatch.setattr(Github, "_call", fake_call)
    assert Github(GithubConfig(token="t")).read() == {}


# ---- stats: a silent source turns to null ------------------------------------------------------

class FlakyStats(StatsProvider):
    capabilities = {"stats.gpu"}

    def __init__(self):
        self.fail = False

    def read(self):
        if self.fail:
            raise RuntimeError("gone")
        return {"gpu": {"load": 42.0}, "ram": {"used_mb": 1, "total_mb": 2}}


async def test_stale_stats_become_null(monkeypatch):
    p = providers.load()
    flaky = FlakyStats()
    p.stats = [flaky]
    c = Companion(Config(), p)
    assert (await c.stats_payload_async())["gpu"] == {"load": 42.0}
    flaky.fail = True
    assert (await c.stats_payload_async())["gpu"] == {"load": 42.0}      # briefly: the last numbers
    monkeypatch.setattr(app_mod, "STATS_STALE_S", 0.0)
    await asyncio.sleep(0.01)
    out = await c.stats_payload_async()
    assert out["gpu"] == {"load": None} and out["ram"] == {"used_mb": None, "total_mb": None}


# ---- redact: tracebacks ------------------------------------------------------------------------

def test_secret_filter_scrubs_tracebacks_and_stack_info():
    stream = io.StringIO()
    handler = logging.StreamHandler(stream)
    handler.addFilter(redact.SecretFilter(["SUPERSECRETTOKEN"]))
    lg = logging.getLogger("review.traceback")
    lg.addHandler(handler)
    lg.setLevel(logging.DEBUG)
    try:
        try:
            raise OSError("GET https://x/?key=SUPERSECRETTOKEN failed")
        except OSError:
            lg.error("session crashed", exc_info=True, stack_info=True)
    finally:
        lg.removeHandler(handler)
    out = stream.getvalue()
    assert "OSError" in out and "***" in out and "SUPERSECRETTOKEN" not in out


# ---- art: bounded retry ------------------------------------------------------------------------

class FlakyCover(MediaProvider):
    capabilities = {"media"}

    def __init__(self):
        self.calls = 0
        self.fail = True

    async def now_playing(self):
        return NowPlaying(playing=True, title="Song", artist="Band")

    async def control(self, command):
        pass

    async def artwork(self):
        self.calls += 1
        if self.fail:
            raise OSError("not yet")
        from test_hardening import png
        return png((0, 0, 255))


async def test_cover_is_retried_a_bounded_number_of_times():
    p = providers.load()
    p.media = FlakyCover()
    c = Companion(Config(), p)
    track = {"title": "Song", "artist": "Band"}
    assert await c.art_frame(track) == art.clear_frame()   # failed: blank for now
    assert await c.art_frame(track) is None                 # too soon to try again
    assert p.media.calls == 1
    for expected in (2, 3):                                 # two more tries, spaced out
        c._art_retry_at = 0.0
        assert await c.art_frame(track) is None             # still failing: board keeps the blank cover
        assert p.media.calls == expected
    c._art_retry_at = 0.0
    assert await c.art_frame(track) is None and p.media.calls == 3      # then it stops


async def test_cover_retry_that_works_is_sent():
    p = providers.load()
    p.media = FlakyCover()
    c = Companion(Config(), p)
    track = {"title": "Song", "artist": "Band"}
    await c.art_frame(track)
    p.media.fail = False
    c._art_retry_at = 0.0
    frame = await c.art_frame(track)
    assert frame[:2] == b"BA" and c._accent
    assert await c.art_frame(track) is None


# ---- auth message, backoff ---------------------------------------------------------------------

class ErrorWs:
    def __init__(self, data):
        self.data = data

    async def send(self, _):
        pass

    async def recv(self):
        return Message("error", self.data).encode()


async def test_auth_error_text_is_clean_and_short():
    c = Companion(Config(host="127.0.0.1", port=1, token="t"), providers.load())
    with pytest.raises(AuthError) as ei:
        await c.session(ErrorWs({"code": "bad_token", "message": "line1\n\x1b[31mred\x07" + "x" * 500}))
    text = str(ei.value)
    assert "\n" not in text and "\x1b" not in text and "\x07" not in text and len(text) < 200


async def _run_dropping(monkeypatch, stable_s, rounds):
    @contextlib.asynccontextmanager
    async def connect(*a, **k):
        yield None

    async def drop(ws):
        raise ConnectionResetError("closed")

    sleeps = []

    async def fake_sleep(s):
        sleeps.append(s)
        if len(sleeps) >= rounds:
            raise asyncio.CancelledError

    monkeypatch.setattr(app_mod.websockets, "connect", connect)
    monkeypatch.setattr(app_mod.asyncio, "sleep", fake_sleep)
    if stable_s is not None:
        monkeypatch.setattr(app_mod, "STABLE_SESSION_S", stable_s)
    c = Companion(Config(host="127.0.0.1", port=1, token="t"), providers.load())
    monkeypatch.setattr(c, "session", drop)
    with pytest.raises(asyncio.CancelledError):
        await c.run()
    return sleeps


async def test_backoff_keeps_growing_when_the_board_drops_us_at_once(monkeypatch):
    assert await _run_dropping(monkeypatch, None, 5) == [1.0, 2.0, 4.0, 8.0, 16.0]


async def test_backoff_resets_after_a_stable_session(monkeypatch):
    assert await _run_dropping(monkeypatch, 0.0, 3) == [1.0, 1.0, 1.0]


# ---- claude settings.json write ----------------------------------------------------------------

def test_write_json_through_a_symlink(tmp_path):
    real = tmp_path / "dotfiles" / "settings.json"
    real.parent.mkdir()
    real.write_text("{}", encoding="utf-8")
    link = tmp_path / "settings.json"
    try:
        link.symlink_to(real)
    except (OSError, NotImplementedError):
        pytest.skip("symlinks not available")
    claude_setup._write_json(link, {"env": {"K": "v"}})
    assert link.is_symlink()                                    # still a link...
    assert json.loads(real.read_text(encoding="utf-8")) == {"env": {"K": "v"}}   # ...to the updated file
    assert not list(tmp_path.rglob("*.bureau-tmp"))


@pytest.mark.skipif(os.name != "posix", reason="POSIX permissions")
def test_write_json_new_file_is_owner_only(tmp_path):
    claude_setup._write_json(tmp_path / "new" / "settings.json", {"a": 1})
    assert (tmp_path / "new" / "settings.json").stat().st_mode & 0o077 == 0


# ---- config errors -----------------------------------------------------------------------------

@pytest.mark.parametrize("body", [
    '[[shortcuts]]\nlabel = "x"\n',                      # no id / kind
    '[[lights]]\nname = "x"\n',                          # no id
    '[[sites]]\nname = "x"\n',                           # no url
    '[board]\nport = "abc"\n',                           # not a number
    '[transit]\nstops = [{route = "1"}]\n',              # no stop
    "[board\n",                                          # not TOML at all
])
def test_malformed_config_is_a_clear_error(tmp_path, monkeypatch, body):
    monkeypatch.setenv("BUREAU_TOKEN", "t")
    path = tmp_path / "config.toml"
    path.write_text(body, encoding="utf-8")
    with pytest.raises(config.ConfigError, match="config.toml"):
        config.load(path)


def test_cli_reports_config_error_without_traceback(tmp_path, monkeypatch):
    from bureau import __main__ as cli

    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path))
    (tmp_path / "config.toml").write_text('[[sites]]\nname = "x"\n', encoding="utf-8")
    with pytest.raises(SystemExit) as ei:
        cli.main(["doctor"])
    assert "config.toml" in str(ei.value.code)
