"""Synced lyrics: the LRC parser, the cache, the LRCLIB client, the feed, and that it is opt-in."""

import asyncio
import io
import json
import urllib.error

import pytest

from bureau import providers
from bureau.app import Companion
from bureau.config import Config, _build
from bureau.feeds import LyricsFeed
from bureau.providers.base import NowPlaying
from bureau.providers.common import lyrics as ly
from bureau.providers.common import net
from bureau.providers.common.lyrics import Lrclib, Lyrics, LyricsConfig, LyricsStore, TrackId, line_at, parse_lrc
from bureau.tools.mock_board import CHECKS
from test_feeds import companion, drive, feed_of, messages

LRC = """[ar:Band]
[ti:Song]
[offset:+0]
[00:01.00]one
[00:03.50]two
[00:05.00][00:09.00]chorus <00:05.20>word
[00:07]
[00:11.123]last
no stamp here
"""


def test_lrc_parser():
    lines = parse_lrc(LRC)
    assert lines == [(1.0, "one"), (3.5, "two"), (5.0, "chorus word"), (7.0, ""),
                     (9.0, "chorus word"), (11.123, "last")]


def test_lrc_offset_and_odd_input():
    assert parse_lrc("[offset:500]\n[00:02.00]a") == [(1.5, "a")]
    assert parse_lrc("[offset:-500]\n[00:02.00]a") == [(2.5, "a")]
    assert parse_lrc("[offset:5000]\n[00:02.00]a") == [(0.0, "a")]
    assert parse_lrc("[offset:oops]\n[00:02.5]a") == [(2.5, "a")]
    assert parse_lrc("") == [] and parse_lrc("just words") == []
    assert parse_lrc("[00:01.50]x\n[00:01.5]y") == [(1.5, "x"), (1.5, "y")]
    long = parse_lrc("[00:01.00]" + "é" * 500)[0][1]
    assert len(long.encode()) <= ly.MAX_LINE_BYTES
    assert len(parse_lrc("\n".join(f"[00:{i % 60:02d}.00]x" for i in range(5000)))) == ly.MAX_LINES


def test_line_at():
    lines = parse_lrc(LRC)
    assert line_at(lines, 0) == ("", "one")
    assert line_at(lines, 1.0) == ("one", "two")
    assert line_at(lines, 6.0) == ("chorus word", "chorus word")      # the empty line is skipped as "next"
    assert line_at(lines, 7.5) == ("", "chorus word")
    assert line_at(lines, 999) == ("last", "")


def test_store_is_lru_and_persists(tmp_path):
    now = [1000.0]
    path = tmp_path / "c.json"
    store = LyricsStore(path, clock=lambda: now[0])
    for i in range(ly.MAX_TRACKS):
        now[0] += 4000                         # (the use time is only refreshed hourly)
        store.put(f"k{i}", [(1.0, str(i))])
    now[0] += 4000
    assert store.get("k0")[0]                  # k0 was used last: it survives...
    now[0] += 4000
    store.put("new", None)
    assert len(store) == ly.MAX_TRACKS
    assert not store.get("k1")[0]              # ...and k1, the oldest unused, went
    again = LyricsStore(path, clock=lambda: now[0])
    assert again.get("new") == (True, None)    # a miss is remembered too
    assert again.get("k0") == (True, [(1.0, "0")])


def test_store_expires_misses_and_survives_a_bad_file(tmp_path):
    now = [0.0]
    store = LyricsStore(tmp_path / "c.json", clock=lambda: now[0])
    store.put("a", None)
    store.put("b", [(1.0, "x")])
    now[0] = ly.MISS_TTL_S + 1
    assert store.get("a") == (False, None)
    assert store.get("b")[0]
    (tmp_path / "bad.json").write_text("{not json", encoding="utf-8")
    assert len(LyricsStore(tmp_path / "bad.json")) == 0


def reply(body, code=200):
    def get(url, headers=None, timeout=20, max_bytes=0):
        get.calls.append((url, headers))
        r = body(url) if callable(body) else body
        if isinstance(r, Exception):
            raise r
        return json.dumps(r).encode()
    get.calls = []
    return get


def not_found(url="u"):
    return urllib.error.HTTPError(url, 404, "Not Found", {}, io.BytesIO(b"{}"))


TRACK = TrackId("Band", "Song", "Album", 120)


def test_lrclib_get_then_search_and_user_agent():
    get = reply(lambda url: not_found() if "/get?" in url else
                [{"duration": 300, "syncedLyrics": "[00:01.00]far"},
                 {"duration": 121, "syncedLyrics": "[00:01.00]near"},
                 {"duration": 120, "plainLyrics": "plain only", "syncedLyrics": None},
                 {"duration": 120, "instrumental": True, "syncedLyrics": "[00:01.00]no"}])
    assert Lrclib(get).find(TRACK) == [(1.0, "near")]
    assert [u.split("?")[0].rsplit("/", 1)[1] for u, _ in get.calls] == ["get", "search"]
    assert "artist_name=Band" in get.calls[0][0] and "duration=120" in get.calls[0][0]
    ua = get.calls[0][1]["User-Agent"]
    assert ua.startswith("Bureau desk display") and "github" not in ua


def test_lrclib_get_hit_and_no_album():
    get = reply({"syncedLyrics": "[00:02.00]hi"})
    assert Lrclib(get).find(TRACK) == [(2.0, "hi")]
    assert len(get.calls) == 1
    get = reply([{"duration": 120, "syncedLyrics": "[00:02.00]hi"}])
    assert Lrclib(get).find(TrackId("Band", "Song")) == [(2.0, "hi")]   # no album: straight to the search
    assert "/search?" in get.calls[0][0]


def test_lrclib_nothing_synced_and_errors():
    assert Lrclib(reply({"instrumental": True, "syncedLyrics": None})).find(TRACK) is None
    get = reply(lambda url: not_found())
    assert Lrclib(get).find(TRACK) is None
    boom = reply(urllib.error.HTTPError("u", 500, "err", {}, io.BytesIO(b"")))
    with pytest.raises(urllib.error.HTTPError):
        Lrclib(boom).find(TRACK)


def test_service_caches_and_backs_off(tmp_path):
    now = [0.0]
    state = {"fail": True}

    class Client:
        calls = 0

        def find(self, track):
            Client.calls += 1
            if state["fail"]:
                raise OSError("down")
            return [(1.0, "x")] if track.title == "Song" else None

    svc = Lyrics(LyricsConfig(True, tmp_path / "c.json"), Client(), clock=lambda: now[0])
    assert svc.resolve(TRACK) == (False, None) and Client.calls == 1
    assert not svc.ready()
    assert svc.resolve(TRACK) == (False, None) and Client.calls == 1      # backing off: no request
    now[0] += ly.ERROR_RETRY_S + 1
    state["fail"] = False
    assert svc.resolve(TRACK) == (True, [(1.0, "x")])
    assert svc.resolve(TRACK) == (True, [(1.0, "x")]) and Client.calls == 2   # from the cache
    assert svc.resolve(TrackId("Band", "Other", "", 10)) == (True, None)      # a miss is cached
    assert svc.resolve(TrackId("Band", "Other", "", 10)) == (True, None) and Client.calls == 3
    assert (tmp_path / "c.json").exists()


# ---- opt-in ------------------------------------------------------------------------------------
class Player:
    capabilities = {"media"}

    def __init__(self, np):
        self.np = np

    async def now_playing(self):
        return self.np

    async def control(self, command):
        pass

    async def artwork(self):
        return None


def test_off_by_default_nothing_is_advertised_and_no_request_is_made(monkeypatch):
    def forbidden(*a, **k):
        raise AssertionError("http_get called with lyrics off")
    monkeypatch.setattr(net, "http_get", forbidden)
    monkeypatch.setattr(ly.net, "http_get", forbidden)
    c = companion(Player(NowPlaying(True, "Song", "Band", position_s=3, duration_s=120, album="Album")))
    assert "media.lyrics" not in c.capabilities
    assert "lyrics" not in [f.name for f in c.active_feeds()]
    # Even asked directly, the service stays off the network.
    svc = feed_of(c, "lyrics").lyrics
    assert not svc.enabled and svc.resolve(TRACK) == (True, None)
    assert _build({}, None).lyrics.enabled is False
    assert _build({"media": {"lyrics": "yes"}}, None).lyrics.enabled is False


def test_config_turns_it_on(tmp_path):
    cfg = _build({"media": {"lyrics": True}}, tmp_path)
    assert cfg.lyrics == LyricsConfig(True, tmp_path / "lyrics-cache.json")
    c = companion(Player(NowPlaying(True, "Song", "Band")), lyrics=cfg.lyrics)
    assert "media.lyrics" in c.capabilities
    c2 = companion(None, lyrics=cfg.lyrics)         # no media on this machine: no lyrics either
    assert "media.lyrics" not in c2.capabilities


# ---- the feed ----------------------------------------------------------------------------------
class FakeLyrics:
    enabled = True

    def __init__(self, lines):
        self.lines, self.asked = lines, []

    def ready(self):
        return True

    def resolve(self, track):
        self.asked.append(track)
        return True, self.lines


@pytest.mark.asyncio
async def test_feed_sends_the_line_when_it_changes():
    c = companion(Player(NowPlaying(True, "Song", "Band", position_s=0, duration_s=120, album="Album")))
    media = feed_of(c, "media")
    now = [100.0]
    fake = FakeLyrics(parse_lrc("[00:02.00]one\n[00:04.00]two\n[00:06.00]three"))
    feed = LyricsFeed(media, fake, clock=lambda: now[0])
    assert feed.capabilities == {"media.lyrics"}

    # Nothing is known until the board has the track.
    assert await feed.read() == {"line": "", "next": ""} and fake.asked == []
    await media.read()
    media.sent, media.sent_at = media._read, now[0]
    assert (await feed.read()) == {"line": "", "next": ""}       # the lookup starts (worker thread)
    await asyncio.sleep(0.2)
    assert fake.asked[0] == TrackId("Band", "Song", "Album", 120)
    assert await feed.read() == {"line": "", "next": "one"}      # before the first line: it is the next one
    now[0] += 1.6                                                 # 0.5 s head + 1.6 s -> 2.1 s
    assert await feed.read() == {"line": "one", "next": "two"}
    now[0] += 4
    assert await feed.read() == {"line": "three", "next": ""}
    media.sent["playing"] = False                                  # paused: the line holds
    now[0] += 100
    assert await feed.read() == {"line": "", "next": "one"}        # position 0, paused
    for payload in ({"line": "x", "next": ""}, {"line": "", "next": ""}):
        assert CHECKS["lyrics"](payload) == []
    assert CHECKS["lyrics"]({"next": "x"}) and CHECKS["lyrics"]({"line": 3})


@pytest.mark.asyncio
async def test_feed_over_a_session_sends_only_changes_and_waits_for_the_media_message():
    c = companion(Player(NowPlaying(True, "Song", "Band", position_s=0, duration_s=120)))
    media = feed_of(c, "media")
    feed = LyricsFeed(media, FakeLyrics([(0.0, "now"), (50.0, "later")]))
    sent, _ = await drive(feed, 4)
    assert messages(sent) == [("lyrics", {"line": "", "next": ""})]      # media has sent nothing yet
    await media.read()
    media.last = {"x": 1}
    await media.after(lambda m: None)                                    # what the runner does after sending
    assert media.sent["title"] == "Song"
    await feed.read()                                                    # starts the lookup...
    await asyncio.sleep(0.2)                                             # ...which finishes in its thread
    sent, _ = await drive(feed, 6)
    assert messages(sent)[0] == ("lyrics", {"line": "now", "next": "later"})
    assert len(messages(sent)) == 1                                      # unchanged lines are not resent
