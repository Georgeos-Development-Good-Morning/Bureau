"""Feeds: everything the companion sends the board, one feed per message type.

A feed says *what* it sends (`name`), *when* (`period` and the policy flags below) and
how to get it (`read`). The FeedRunner owns the rest for every feed alike: the loop,
sending, change detection, backing off after a failed read, and telling the feed that a
new session began (the board has nothing yet). `Companion.session` runs the list.

Adding an integration is one Feed in `Companion.feeds`: nothing else in the session
loop, `hello`'s capabilities or `bureau doctor` needs to know about it.
"""

from __future__ import annotations

import asyncio
import time
from typing import Any, Awaitable, Callable

from . import art
from .cover import Cover
from .protocol import Message, clip_utf8
from .providers.base import MediaProvider, StatsProvider
from .providers.common.lyrics import Lyrics, TrackId, line_at
from .providers.common.stats import NULL_SECTIONS

STATS_PERIOD_S = 1.0
MEDIA_PERIOD_S = 1.0
TRANSIT_PERIOD_S = 60.0
GITHUB_PERIOD_S = 300.0
LIGHTS_PERIOD_S = 1.0
LIGHTS_NAP_S = 0.1
COUNTDOWNS_PERIOD_S = 600.0
UPTIME_PERIOD_S = 60.0
CLAUDE_PERIOD_S = 1.0
CLAUDE_TIMEOUT_S = 5.0

# Time limits. A read that takes longer is abandoned for this round (its worker
# thread finishes in the background; a new one isn't started until it has), so
# a hung DNS lookup or a stuck osascript can never hold up anything else.
STATS_READ_TIMEOUT_S = 0.8          # the heartbeat still goes out on time
STATS_STALE_S = 10.0                # a source silent this long is sent as unknown (null), not as its last numbers
MEDIA_TIMEOUT_S = 6.0
LYRICS_PERIOD_S = 0.25              # how late a lyric line can be (it is sent only when the line changes)
LYRIC_LINE_BYTES = 150              # what is sent of a line (the board shows two lines of it at most)
PROVIDER_TIMEOUT_S = 90.0           # network integrations (each request has its own 10-20 s limit)
MAX_BACKOFF_S = 15 * 60.0

Send = Callable[[Any], Awaitable[None]]     # str: a JSON message; bytes: a binary frame


class Troubles:
    """Logs a part going wrong (or recovering) once, not every second."""

    def __init__(self, log) -> None:
        self.log = log
        self.failing: dict[str, str] = {}   # what last went wrong per part

    def __call__(self, part: str, error: BaseException | str | None) -> None:
        if error is None:
            if self.failing.pop(part, None) is not None:
                self.log.info("%s is working again", part)
            return
        text = error if isinstance(error, str) else f"{type(error).__name__}: {error}"
        if self.failing.get(part) != text:
            self.failing[part] = text
            self.log.warning("%s failed: %s", part, text)


class Poller:
    """Runs a blocking read in a worker thread: one at a time, with a time limit."""

    def __init__(self, name: str, read: Callable[[], Any], timeout: float) -> None:
        self.name, self.read, self.timeout = name, read, timeout
        self._pending: asyncio.Future | None = None

    async def poll(self) -> Any:
        loop = asyncio.get_running_loop()
        if self._pending is not None and self._pending.get_loop() is not loop:
            self._pending = None          # left over from another event loop (tests)
        if self._pending is None:
            self._pending = asyncio.ensure_future(asyncio.to_thread(self.read))
        done, _ = await asyncio.wait({self._pending}, timeout=self.timeout)
        if not done:
            raise TimeoutError(f"{self.name} took longer than {self.timeout:g} s")
        fut, self._pending = self._pending, None
        return fut.result()


class Feed:
    """The interface every outbound integration satisfies. Subclasses set the class
    attributes and write `read`; the FeedRunner does the rest."""

    name = ""                          # the message type
    capability: str | None = None      # runs only when it has this capability itself (None: always)
    period = 1.0                       # seconds between rounds
    always = False                     # send every reading (the board ages it); False: only one that changed
    backoff = False                    # a failed read waits longer each time (network integrations)
    steady = False                     # the period runs from a round's start, not its end (the heartbeat)
    nap: float | None = None           # rest in naps this long, so refresh() is acted on at once
    sample_label: str | None = None    # `bureau doctor` shows sample() under this label

    last: dict[str, Any] | None = None  # what the board last got from this feed (the runner keeps it)
    refreshed = False                   # refresh() was called since this round began

    @property
    def capabilities(self) -> set[str]:
        """What this feed adds to `hello`."""
        return set()

    @property
    def active(self) -> bool:
        """Whether a session runs this feed on this machine, with this config."""
        return self.capability is None or self.capability in self.capabilities

    def begin(self, welcome: dict[str, Any]) -> None:
        """A new session began (the board, maybe just restarted, has nothing yet).
        `welcome` is the board's reply to `hello`. The runner has already forgotten `last`."""

    async def read(self) -> dict[str, Any] | None:
        """This round's payload; None when there is nothing to send. May raise."""
        raise NotImplementedError

    async def after(self, send: Send) -> None:
        """Once a round, after its message (sent or not): what follows it, if anything."""

    def refresh(self) -> None:
        """Send the next reading even if it equals the last one (after an action from the board)."""
        self.last = None
        self.refreshed = True

    def sample(self) -> Any:
        """Blocking: one reading for `bureau doctor`."""
        raise NotImplementedError


class FeedRunner:
    """Runs feeds for one session: `send` is the connection, `trouble` the log.

    Each feed's failures stay its own: only a dead connection (`send` raising) ends
    `run`. That keeps the heartbeat, media and the other pages going whatever one
    integration does. `sleep` and `clock` are replaceable for tests.
    """

    def __init__(self, send: Send, trouble: Callable[[str, BaseException | str | None], None], *,
                 sleep: Callable[[float], Awaitable[None]] = asyncio.sleep,
                 clock: Callable[[], float] | None = None) -> None:
        self.send, self.trouble, self.sleep = send, trouble, sleep
        self.clock = clock or (lambda: asyncio.get_running_loop().time())

    async def run(self, feed: Feed, welcome: dict[str, Any]) -> None:
        feed.last = None
        try:
            feed.begin(welcome)
        except Exception as e:      # reported on its own: a good read later doesn't mean this got better
            self.trouble(f"{feed.name} (start)", e)
        failures = 0
        while True:
            feed.refreshed = False
            started = self.clock()
            delay = feed.period
            try:
                payload = await feed.read()
            except Exception as e:      # timeout or a bug in the integration: keep going
                payload = None
                if feed.backoff:
                    failures += 1
                    delay = min(feed.period * 2 ** failures, max(feed.period, MAX_BACKOFF_S))
                    self.trouble(feed.name, f"{type(e).__name__}: {e} (next try in {delay:.0f} s)")
                else:
                    self.trouble(feed.name, e)
            else:
                failures = 0
                self.trouble(feed.name, None)
            if payload is not None and (feed.always or payload != feed.last):
                await self.send(Message(feed.name, payload).encode())
                feed.last = payload
            await feed.after(self.send)
            if feed.steady:
                delay = max(0.0, delay - (self.clock() - started))
            await self._rest(feed, delay)

    async def _rest(self, feed: Feed, delay: float) -> None:
        if feed.nap is None:
            await self.sleep(delay)
            return
        # Short naps, so a tap's result goes out without waiting a full period.
        # Only a refresh ends the rest early: a feed with nothing sent yet (its reads are
        # failing) still rests, or the loop would spin without ever yielding.
        for _ in range(int(delay / feed.nap)):
            if feed.refreshed:
                break
            await self.sleep(feed.nap)


# ---- the feeds ------------------------------------------------------------------------------

def _null_like(section: dict[str, Any]) -> dict[str, Any]:
    """The same keys as a stats reading, every value unknown (null)."""
    out: dict[str, Any] = {}
    for key, value in section.items():
        if key in NULL_SECTIONS:
            out[key] = dict(NULL_SECTIONS[key])
        elif isinstance(value, dict):
            out[key] = {k: None for k in value}
        else:
            out[key] = None
    return out


class StatsFeed(Feed):
    """The heartbeat: every stats source, once a second, never late."""

    name = "stats"
    period = STATS_PERIOD_S
    always = True
    steady = True
    sample_label = "sample stats"

    def __init__(self, sources: list[StatsProvider], trouble: Callable[[str, BaseException | str | None], None]) -> None:
        self.sources, self.trouble = sources, trouble
        # Kept across sessions, so a read still stuck from the last one isn't doubled.
        self._pollers: list[Poller] | None = None
        self._last: dict[int, dict[str, Any]] = {}
        self._ok: dict[int, float] = {}    # when each source last gave a fresh value

    async def read(self) -> dict[str, Any]:
        """Every stats source at once, each in its own thread with its own time limit.

        A source that is slow (ioreg, a wedged driver) or broken contributes its
        last good numbers for STATS_STALE_S, then unknown (null); the others are
        unaffected. Never raises, and returns within STATS_READ_TIMEOUT_S.
        """
        if self._pollers is None:
            self._pollers = [Poller(f"stats ({type(sp).__name__})", sp.read, STATS_READ_TIMEOUT_S)
                             for sp in self.sources if sp.capabilities]

        async def one(i: int, poller: Poller) -> dict[str, Any]:
            try:
                self._last[i] = await poller.poll()
                self._ok[i] = time.monotonic()
                self.trouble(poller.name, None)
            except Exception as e:
                self.trouble(poller.name, e)
            last = self._last.get(i, {})
            if last and time.monotonic() - self._ok.get(i, 0.0) > STATS_STALE_S:
                return _null_like(last)
            return last

        data: dict[str, Any] = {}
        for part in await asyncio.gather(*(one(i, p) for i, p in enumerate(self._pollers))):
            data.update(part)
        return data

    def sample(self) -> dict[str, Any]:
        """Blocking: every stats source in turn."""
        data: dict[str, Any] = {}
        for sp in self.sources:
            if not sp.capabilities:
                continue
            part = f"stats ({type(sp).__name__})"
            try:
                data.update(sp.read())
                self.trouble(part, None)
            except Exception as e:     # one sensor source failing leaves the others alone
                self.trouble(part, e)
        return data


class MediaFeed(Feed):
    """Now playing, sent when it changes, with the track's cover after it."""

    name = capability = "media"
    period = MEDIA_PERIOD_S

    def __init__(self, media: MediaProvider, cover: Cover) -> None:
        self.media, self.cover = media, cover
        self.now: dict[str, Any] = {}       # the player's last state, for checking seek / volume
        self.with_art = False
        self._frame: bytes | None = None    # the cover frame that follows this round's message
        self.sent: dict[str, Any] | None = None   # the last `media` payload the board really got...
        self.sent_at = 0.0                  # ...and when it was read (time.monotonic), for the lyrics
        self.album: str | None = None
        self._read_at = 0.0
        self._read: dict[str, Any] | None = None

    @property
    def capabilities(self) -> set[str]:
        return set(self.media.capabilities)

    def begin(self, welcome: dict[str, Any]) -> None:
        self.with_art = art.available()
        self._frame = None
        self.sent = None
        self.cover.begin(welcome.get("art_max"))

    async def read(self) -> dict[str, Any]:
        np = await asyncio.wait_for(self.media.now_playing(), MEDIA_TIMEOUT_S)
        payload = np.to_payload()
        self.now = dict(payload)
        self.album = np.album
        self._read, self._read_at = dict(payload), time.monotonic()
        self._frame = await self.cover.frame(payload) if self.with_art else None
        if self.cover.accent and payload.get("title"):
            payload["accent"] = self.cover.accent
        return payload

    async def after(self, send: Send) -> None:
        # Only what was read *and* sent counts for the lyrics: a new track's lines must not
        # reach the board before its `media` message does (the board drops lyrics on a new track).
        if self._read is not None and self.last is not None:
            self.sent, self.sent_at = self._read, self._read_at
        frame, self._frame = self._frame, None
        if frame is not None:
            await send(frame)       # bytes: goes out as a binary frame


class LyricsFeed(Feed):
    """The line of lyrics being sung and the next one, sent when the line changes.

    The board is dumb: it shows what it is given. The position comes from the media feed's last
    message plus the time since (the player is only read once a second), so lines change within
    LYRICS_PERIOD_S of when they should. Only runs when `[media] lyrics = true`; with it off the
    capability is not advertised and nothing here touches the network. The lookup runs in a
    worker thread, one at a time, so the media feed never waits for it.
    """

    name = "lyrics"
    capability = "media.lyrics"
    period = LYRICS_PERIOD_S
    steady = True
    HEAD_S = 0.5     # the player's position is whole seconds (cut, not rounded): half a second on average

    def __init__(self, media_feed: MediaFeed, lyrics: Lyrics, clock: Callable[[], float] = time.monotonic) -> None:
        self.media_feed, self.lyrics, self.clock = media_feed, lyrics, clock
        self._key: str | None = None
        self._lines: list | None = None      # of the current track; None: none (yet)
        self._resolved = False
        self._job: asyncio.Future | None = None
        self._job_key: str | None = None

    @property
    def capabilities(self) -> set[str]:
        return {"media.lyrics"} if self.lyrics.enabled and "media" in self.media_feed.capabilities else set()

    def _track(self) -> tuple[TrackId | None, dict[str, Any]]:
        sent = self.media_feed.sent or {}
        title, artist = sent.get("title"), sent.get("artist")
        if not title or not artist or not isinstance(title, str) or not isinstance(artist, str):
            return None, sent
        return TrackId(artist, title, self.media_feed.album or "", int(sent.get("duration_s") or 0)), sent

    async def read(self) -> dict[str, Any]:
        track, sent = self._track()
        key = track.key if track else None
        if key != self._key:                   # a new track: nothing known about it yet
            self._key, self._lines, self._resolved = key, None, False
        if self._job is not None and self._job.done():
            job, self._job = self._job, None
            if self._job_key == self._key:
                try:
                    self._resolved, self._lines = job.result()
                except Exception:
                    self._resolved, self._lines = False, None
        if track and not self._resolved and self._job is None and self.lyrics.ready():
            self._job_key = key
            self._job = asyncio.ensure_future(asyncio.to_thread(self.lyrics.resolve, track))
        if not self._lines:
            return {"line": "", "next": ""}
        pos = float(sent.get("position_s") or 0)
        if sent.get("playing"):
            pos += max(0.0, self.clock() - self.media_feed.sent_at) + self.HEAD_S
        current, nxt = line_at(self._lines, pos)
        return {"line": clip_utf8(current, LYRIC_LINE_BYTES), "next": clip_utf8(nxt, LYRIC_LINE_BYTES)}


class PolledFeed(Feed):
    """A network integration read every `period` in a worker thread. Every reading is sent,
    changed or not: the board shows how old it is (Transit greys out after 150 s)."""

    always = True
    backoff = True

    def __init__(self, name: str, period: float, source: Any, timeout: float | None = None) -> None:
        """`source` has `capabilities` and a blocking `read()` returning the payload."""
        self.name = self.capability = self.sample_label = name
        self.period, self.source = period, source
        # Kept across sessions, so a read still stuck from the last one isn't doubled.
        self._poller = Poller(name, source.read, PROVIDER_TIMEOUT_S if timeout is None else timeout)

    @property
    def capabilities(self) -> set[str]:
        return set(self.source.capabilities)

    async def read(self) -> dict[str, Any]:
        return await self._poller.poll()

    def sample(self) -> Any:
        return self.source.read()


class LightsFeed(Feed):
    """The lights' state, sent when it changes; at once after a tap (refresh)."""

    name = capability = sample_label = "lights"
    period = LIGHTS_PERIOD_S
    nap = LIGHTS_NAP_S

    def __init__(self, lights: Any) -> None:
        self.lights = lights

    @property
    def capabilities(self) -> set[str]:
        return set(self.lights.capabilities)

    def begin(self, welcome: dict[str, Any]) -> None:
        self.lights.start()

    async def read(self) -> dict[str, Any]:
        return self.lights.payload()

    def sample(self) -> Any:
        return self.lights.payload()


class ClaudeFeed(Feed):
    """Agent sessions and usage. Local files only, so every second; the tracker returns
    None when there's nothing new. Each round also hands its alerts to `alert`."""

    name = capability = "claude"
    period = CLAUDE_PERIOD_S
    always = True

    def __init__(self, tracker: Any, alert: Callable[[list[tuple[str, str]], bool], None]) -> None:
        self.tracker, self.alert = tracker, alert
        self._poller = Poller("claude", tracker.update, CLAUDE_TIMEOUT_S)

    @property
    def capabilities(self) -> set[str]:
        return set(self.tracker.capabilities)

    def begin(self, welcome: dict[str, Any]) -> None:
        self.tracker.resend()

    async def read(self) -> dict[str, Any] | None:
        return await self._poller.poll()

    async def after(self, send: Send) -> None:
        self.alert(self.tracker.take_alerts(), self.tracker.take_usage_alert())
