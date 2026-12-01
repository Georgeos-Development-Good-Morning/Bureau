"""Feeds and the FeedRunner (feeds.py), through the feed interface: no socket, no real waiting.

`drive` runs one feed the way a session does, with a `send` that records and a `sleep`
that only counts, and stops it after a number of sleeps.
"""

import datetime
import io
import json


import pytest

from bureau import feeds, providers
from bureau.app import Companion
from bureau.config import Config
from bureau.feeds import ClaudeFeed, Feed, FeedRunner, LightsFeed, PolledFeed, StatsFeed, Troubles
from bureau.providers.base import MediaProvider, NowPlaying, NullMedia, StatsProvider
from bureau.providers.common.lights import LightConfig, Lights
from bureau.tools.mock_board import check_lights, check_media


class Stop(Exception):
    pass


class Log:
    def __init__(self):
        self.lines = []

    def info(self, fmt, *args):
        self.lines.append(fmt % args)

    warning = info


async def drive(feed, sleeps, welcome=None, clock=lambda: 0.0, trouble=None, on_sleep=None):
    """-> (everything sent, every sleep asked for), after `sleeps` sleeps."""
    sent, slept = [], []

    async def send(data):
        sent.append(data)

    async def sleep(seconds):
        slept.append(seconds)
        if on_sleep:
            on_sleep(len(slept))
        if len(slept) >= sleeps:
            raise Stop

    runner = FeedRunner(send, trouble or (lambda part, error: None), sleep=sleep, clock=clock)
    with pytest.raises(Stop):
        await runner.run(feed, welcome or {})
    return sent, slept


def messages(sent):
    """The JSON messages in `sent` as (type, data); binary frames are left out."""
    return [(m["type"], m["data"]) for m in (json.loads(s) for s in sent if isinstance(s, str))]


def companion(media=None, **cfg):
    p = providers.load()
    p.media = media or NullMedia()
    return Companion(Config(**cfg), p)


def feed_of(c, name):
    return next(f for f in c.feeds if f.name == name)


class Source:
    """A network integration: `readings` in turn (an exception is raised), the last one forever."""

    def __init__(self, name, *readings):
        self.capabilities = {name}
        self.readings = list(readings)
        self.reads = 0

    def read(self):
        self.reads += 1
        r = self.readings.pop(0) if len(self.readings) > 1 else self.readings[0]
        if isinstance(r, BaseException):
            raise r
        return r


# ---- the companion's list ------------------------------------------------------------------

def test_the_companion_has_one_feed_per_message_type():
    c = companion()
    assert [f.name for f in c.feeds] == ["stats", "media", "lyrics", "transit", "github", "countdowns", "uptime",
                                         "lights", "claude"]
    assert [f.name for f in c.active_feeds()] == ["stats"]       # nothing configured: the heartbeat only
    # Its capabilities are what its feeds (and the OS providers) offer; a feed runs when it has its own.
    c.feeds.append(PolledFeed("github", 300.0, Source("github", {})))
    assert "github" in c.capabilities and c.active_feeds() == [c.feeds[0], c.feeds[-1]]


def test_every_feed_keeps_its_period_and_policy():
    c = companion()
    table = {f.name: (f.period, f.always, f.backoff, f.steady, f.nap) for f in c.feeds}
    assert table == {
        "stats": (1.0, True, False, True, None),             # the heartbeat: every second, never late
        "media": (1.0, False, False, False, None),           # on change
        "lyrics": (0.25, False, False, True, None),          # on change: the line being sung
        "transit": (60.0, True, True, False, None),          # every reading: the board ages it
        "github": (300.0, True, True, False, None),
        "countdowns": (600.0, True, True, False, None),
        "uptime": (60.0, True, True, False, None),
        "lights": (1.0, False, False, False, 0.1),           # on change, and at once after a tap
        "claude": (1.0, True, False, False, None),           # the tracker says when there is news
    }
    assert feed_of(c, "transit").source is c.transit and feed_of(c, "github").source is c.github
    assert feed_of(c, "countdowns").source is c.countdowns and feed_of(c, "uptime").source is c.uptime
    assert feed_of(c, "lights").lights is c.lights and feed_of(c, "claude").tracker is c.claude


# ---- network integrations --------------------------------------------------------------------

@pytest.mark.parametrize("name", ["transit", "github", "countdowns", "uptime"])
async def test_a_network_feed_sends_every_reading_changed_or_not(name):
    real = feed_of(companion(), name)
    payload = {"sample": [1, 2, 3]}
    feed = PolledFeed(name, real.period, Source(name, payload))
    sent, slept = await drive(feed, sleeps=3)
    assert messages(sent) == [(name, payload)] * 3          # the same reading, three times
    assert slept == [real.period] * 3


async def test_a_failing_network_feed_backs_off_then_recovers():
    log = Log()
    boom = KeyError("bug in a provider")
    feed = PolledFeed("transit", 60.0, Source("transit", boom, boom, boom, boom, boom, {"ok": 1}))
    sent, slept = await drive(feed, sleeps=7, trouble=Troubles(log))
    assert slept == [120.0, 240.0, 480.0, 900.0, 900.0, 60.0, 60.0]      # doubling, 15 minutes at most
    assert messages(sent) == [("transit", {"ok": 1})] * 2
    assert log.lines[0] == "transit failed: KeyError: 'bug in a provider' (next try in 120 s)"
    assert log.lines[-1] == "transit is working again"


async def test_a_slow_feed_never_waits_less_than_its_period():
    feed = PolledFeed("countdowns", 1800.0, Source("countdowns", OSError("offline")))
    _, slept = await drive(feed, sleeps=2)
    assert slept == [1800.0, 1800.0]


# ---- stats -----------------------------------------------------------------------------------

class TimedStats(StatsProvider):
    capabilities = {"stats.cpu"}

    def __init__(self, clock, takes):
        self.clock, self.takes = clock, list(takes)

    def read(self):
        self.clock.t += self.takes.pop(0)
        return {"cpu": {"load": 1.0}}


class Clock:
    def __init__(self):
        self.t = 100.0

    def __call__(self):
        return self.t


async def test_the_heartbeat_is_counted_from_the_start_of_each_round():
    clock = Clock()
    stats = StatsFeed([TimedStats(clock, [0.25, 0.0, 1.5])], lambda part, error: None)
    sent, slept = await drive(stats, sleeps=3, clock=clock)
    assert messages(sent) == [("stats", {"cpu": {"load": 1.0}})] * 3     # every second, changed or not
    assert slept == [0.75, 1.0, 0.0]                                    # a slow read is not added on top


def test_stats_sample_reads_every_source_and_survives_a_broken_one():
    class Broken(StatsProvider):
        capabilities = {"stats.gpu"}

        def read(self):
            raise RuntimeError("driver went away")

    log = Log()
    stats = StatsFeed([TimedStats(Clock(), [0.0]), Broken()], Troubles(log))
    assert stats.sample() == {"cpu": {"load": 1.0}}
    assert log.lines == ["stats (Broken) failed: RuntimeError: driver went away"]


# ---- media -----------------------------------------------------------------------------------

def png(color):
    from PIL import Image

    buf = io.BytesIO()
    Image.new("RGB", (64, 64), color).save(buf, "PNG")
    return buf.getvalue()


class Player(MediaProvider):
    capabilities = {"media"}

    def __init__(self, cover=None):
        self.cover, self.title, self.fail = cover, "Song", None

    async def now_playing(self):
        if self.fail:
            raise self.fail
        return NowPlaying(playing=True, title=self.title, artist="Band")

    async def control(self, command):
        pass

    async def artwork(self):
        return self.cover


async def test_media_is_sent_when_it_changes_with_its_cover_after_it():
    player = Player(png((29, 185, 84)))
    c = companion(player)
    feed = c.media_feed
    assert feed in c.active_feeds()

    def change_track(n):
        if n == 2:
            player.title = "Other"

    sent, slept = await drive(feed, sleeps=4, on_sleep=change_track)
    assert slept == [1.0] * 4
    kinds = ["frame" if isinstance(s, bytes) else json.loads(s)["data"]["title"] for s in sent]
    assert kinds == ["Song", "frame", "Other", "frame"]         # once per track, the cover right after
    first = messages(sent)[0][1]
    assert first["accent"] == "#1EBF57" and check_media(first) == []
    assert sent[1][:2] == b"BA"


async def test_media_is_sent_again_in_a_new_session_and_after_refresh():
    c = companion(Player(None))
    feed = c.media_feed
    sent, _ = await drive(feed, sleeps=2)
    assert [t for t, _ in messages(sent)] == ["media"]           # the second round had nothing new
    sent, _ = await drive(feed, sleeps=1)                        # a new session: the board has nothing
    assert [t for t, _ in messages(sent)] == ["media"]

    def tapped(n):
        if n == 1:
            feed.refresh()                                       # what a media action does

    sent, _ = await drive(feed, sleeps=3, on_sleep=tapped)
    assert [t for t, _ in messages(sent)] == ["media", "media"]


async def test_a_failing_player_is_reported_once_and_sends_nothing():
    player = Player(None)
    player.fail = RuntimeError("Music got an error")
    log = Log()
    sent, slept = await drive(companion(player).media_feed, sleeps=3, trouble=Troubles(log))
    assert sent == [] and slept == [1.0] * 3                     # no back-off: the player is local
    assert log.lines == ["media failed: RuntimeError: Music got an error"]


# ---- lights ----------------------------------------------------------------------------------

class FakeLights:
    capabilities = {"lights"}

    def __init__(self, *payloads, start_error=None):
        self.payloads, self.start_error, self.started = list(payloads), start_error, 0

    def start(self):
        self.started += 1
        if self.start_error:
            raise self.start_error

    def payload(self):
        return self.payloads.pop(0) if len(self.payloads) > 1 else self.payloads[0]


async def test_lights_are_sent_when_they_change_in_short_naps():
    off, on = {"lights": [{"id": "desk", "on": False}]}, {"lights": [{"id": "desk", "on": True}]}
    lights = FakeLights(off, off, on)
    sent, slept = await drive(LightsFeed(lights), sleeps=30)
    assert messages(sent) == [("lights", off), ("lights", on)]
    assert slept == [0.1] * 30 and lights.started == 1          # ten naps a round


async def test_a_tap_sends_the_lights_at_once():
    state = {"lights": [{"id": "desk", "on": False}]}
    feed = LightsFeed(FakeLights(state))

    def tap(n):
        if n == 3:
            feed.refresh()                                      # what a light action does

    sent, slept = await drive(feed, sleeps=13, on_sleep=tap)
    # Three naps into the first round the tap ends it: the state goes out again, then full rounds.
    assert messages(sent) == [("lights", state)] * 2 and len(slept) == 13


async def test_lights_that_cannot_start_are_reported_and_still_polled():
    log = Log()
    state = {"lights": []}
    feed = LightsFeed(FakeLights(state, start_error=OSError("port in use")))
    sent, _ = await drive(feed, sleeps=1, trouble=Troubles(log))
    assert messages(sent) == [("lights", state)]
    assert log.lines == ["lights (start) failed: OSError: port in use"]


async def test_lights_that_cannot_be_read_yet_still_rest_between_tries():
    # Regression: with nothing sent yet, a failing read skipped every nap, and the loop
    # (which then never awaits) held the whole event loop: no heartbeat, no reconnect.
    class Unreadable(FakeLights):
        def payload(self):
            raise RuntimeError("no state yet")

    log = Log()
    sent, slept = await drive(LightsFeed(Unreadable()), sleeps=20, trouble=Troubles(log))
    assert sent == [] and slept == [0.1] * 20
    assert log.lines == ["lights failed: RuntimeError: no state yet"]


async def test_the_real_lights_payload_reaches_the_board_through_the_runner():
    lights = Lights([LightConfig("movie", "Movie time", "apple", shortcut="Movie")], lambda name: None)
    c = companion()
    c.lights_feed.lights = lights
    assert c.lights_feed in c.active_feeds()
    sent, _ = await drive(c.lights_feed, sleeps=1)
    (kind, data), = messages(sent)
    assert kind == "lights" and data == {"lights": [{"id": "movie", "name": "Movie time", "kind": "scene"}]}
    assert check_lights(data) == []


# ---- claude ----------------------------------------------------------------------------------

class FakeTracker:
    capabilities = {"claude"}

    def __init__(self, *updates):
        self.updates, self.resent, self.alerts = list(updates), 0, [("s1", "permission")]

    def resend(self):
        self.resent += 1

    def update(self):
        u = self.updates.pop(0)
        if isinstance(u, BaseException):
            raise u
        return u

    def take_alerts(self):
        out, self.alerts = self.alerts, []
        return out

    def take_usage_alert(self):
        return False


async def test_claude_sends_what_the_tracker_gives_and_hands_over_alerts_every_round():
    news = {"sessions": []}
    tracker = FakeTracker(news, None, RuntimeError("spool unreadable"), news)
    handed = []
    log = Log()
    feed = ClaudeFeed(tracker, lambda alerts, usage_hit: handed.append((alerts, usage_hit)))
    sent, slept = await drive(feed, sleeps=4, trouble=Troubles(log))
    assert tracker.resent == 1                                   # a new session: send whatever the state is
    assert messages(sent) == [("claude", news)] * 2              # None is "nothing new"; the tracker dedups
    assert slept == [1.0] * 4                                    # local files: no back-off after a failure
    assert handed == [([("s1", "permission")], False)] + [([], False)] * 3      # failed round included
    assert log.lines == ["claude failed: RuntimeError: spool unreadable", "claude is working again"]


# ---- the runner ------------------------------------------------------------------------------

async def test_state_is_sent_again_in_the_next_session():
    # There is no outbox for a board that was away: a feed that sends only changes (lights) forgets
    # what it sent when a session begins, so the board gets the latest state again on reconnect.
    state = {"lights": [{"id": "a", "name": "A"}]}
    feed = LightsFeed(FakeLights(state))
    first, _ = await drive(feed, sleeps=2)
    state["lights"] = [{"id": "a", "name": "A", "on": True}]       # changed while the board was away
    second, _ = await drive(feed, sleeps=2)
    assert messages(first) == [("lights", {"lights": [{"id": "a", "name": "A"}]})]
    assert messages(second) == [("lights", state)]

async def test_a_feed_whose_begin_fails_still_runs():
    class Odd(Feed):
        name = "odd"
        always = True

        def begin(self, welcome):
            raise ValueError("bad welcome")

        async def read(self):
            return {"n": 1}

    log = Log()
    sent, _ = await drive(Odd(), sleeps=1, trouble=Troubles(log))
    assert messages(sent) == [("odd", {"n": 1})] and log.lines == ["odd (start) failed: ValueError: bad welcome"]


async def test_begin_gets_the_boards_welcome():
    seen = []

    class Curious(Feed):
        name = "curious"

        def begin(self, welcome):
            seen.append(welcome)

        async def read(self):
            return None

    await drive(Curious(), sleeps=1, welcome={"art_max": 352})
    assert seen == [{"art_max": 352}]


def test_doctor_shows_a_sample_of_each_active_feed(monkeypatch, tmp_path, capsys):
    from bureau import __main__ as cli

    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path))
    monkeypatch.setenv("BUREAU_TOKEN", "t")
    soon = (datetime.date.today() + datetime.timedelta(days=10)).isoformat()
    (tmp_path / "config.toml").write_text(f'[[countdowns.events]]\ntitle = "Launch"\ndate = "{soon}"\n',
                                          encoding="utf-8")
    cli.main(["doctor"])
    out = capsys.readouterr().out
    assert "capabilities: " in out and "countdowns" in out.split("capabilities: ")[1].splitlines()[0]
    # Stats first, then each configured integration under its own name: the session's order.
    assert out.index("sample stats: {") < out.index("countdowns: {") and '"title": "Launch"' in out
    for absent in ("transit: ", "github: ", "uptime: ", "lights: ", "media: "):
        assert absent not in out
    assert "\nclaude: " in out                                  # claude has its own part of the report


def test_feeds_module_keeps_the_old_timing_numbers():
    assert (feeds.STATS_PERIOD_S, feeds.MEDIA_PERIOD_S, feeds.LIGHTS_PERIOD_S, feeds.CLAUDE_PERIOD_S) == (1, 1, 1, 1)
    assert (feeds.TRANSIT_PERIOD_S, feeds.GITHUB_PERIOD_S, feeds.COUNTDOWNS_PERIOD_S, feeds.UPTIME_PERIOD_S) == (
        60, 300, 600, 60)
    assert (feeds.STATS_READ_TIMEOUT_S, feeds.MEDIA_TIMEOUT_S, feeds.CLAUDE_TIMEOUT_S, feeds.PROVIDER_TIMEOUT_S,
            feeds.MAX_BACKOFF_S, feeds.STATS_STALE_S) == (0.8, 6.0, 5.0, 90.0, 900.0, 10.0)
