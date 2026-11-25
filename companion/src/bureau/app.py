"""The companion's main loop. No OS-specific code in here."""

from __future__ import annotations

import asyncio
import logging
from typing import Any, Callable

import websockets
from websockets.exceptions import ConnectionClosed

from . import __version__, art, protocol
from .config import Config
from .protocol import Message
from .providers import Providers
from .providers.base import StatsProvider
from .providers.common.claude import ClaudeTracker
from .providers.common.countdowns import Countdowns
from .providers.common.github import Github
from .providers.common.lights import Lights
from .providers.common.transit_stm import StmTransit
from .providers.common.uptime import Uptime

log = logging.getLogger(__name__)

MEDIA_COMMANDS = frozenset({"play_pause", "next", "prev"})

STATS_PERIOD_S = 1.0
MEDIA_PERIOD_S = 1.0
TRANSIT_PERIOD_S = 60.0
GITHUB_PERIOD_S = 300.0
LIGHTS_PERIOD_S = 1.0
COUNTDOWNS_PERIOD_S = 600.0
UPTIME_PERIOD_S = 60.0
CLAUDE_PERIOD_S = 1.0
CLAUDE_TIMEOUT_S = 5.0
HELLO_TIMEOUT_S = 5.0

# Time limits. A read that takes longer is abandoned for this round (its worker
# thread finishes in the background; a new one isn't started until it has), so
# a hung DNS lookup or a stuck osascript can never hold up anything else.
STATS_READ_TIMEOUT_S = 0.8          # the heartbeat still goes out on time
MEDIA_TIMEOUT_S = 6.0
ART_TIMEOUT_S = 12.0
ACTION_TIMEOUT_S = 10.0
PROVIDER_TIMEOUT_S = 90.0           # network integrations (each request has its own 10-20 s limit)
MAX_BACKOFF_S = 15 * 60.0


class AuthError(RuntimeError):
    pass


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


def _short(value: Any, n: int = 64) -> str:
    text = repr(value)
    return text if len(text) <= n else text[:n] + "…"


class Companion:
    def __init__(self, config: Config, providers: Providers) -> None:
        self.config = config
        self.p = providers
        self._last_media: dict[str, Any] | None = None
        self.transit = StmTransit(config.transit)
        self.github = Github(config.github)
        runner = providers.shortcuts
        self.lights = Lights(config.lights,
                             runner.run_apple_shortcut if runner.has_apple_shortcuts else None)
        self._last_lights: dict[str, Any] | None = None
        self.countdowns = Countdowns(config.countdowns)
        self.uptime = Uptime(config.sites)
        self.claude = ClaudeTracker(config.claude)
        self._art_for: tuple | None = None   # the track whose cover the board has
        self._accent: str | None = None      # that cover's accent colour
        self._failing: dict[str, str] = {}   # what last went wrong per part, to log changes only
        # Kept across reconnects, so a read still stuck from the last session isn't doubled.
        self._stat_pollers: list[tuple[StatsProvider, Poller]] | None = None
        self._stat_last: dict[int, dict[str, Any]] = {}
        self._pollers = {
            "transit": Poller("transit", self.transit.read, PROVIDER_TIMEOUT_S),
            "github": Poller("github", self.github.read, PROVIDER_TIMEOUT_S),
            "countdowns": Poller("countdowns", self.countdowns.read, PROVIDER_TIMEOUT_S),
            "uptime": Poller("uptime", self.uptime.read, PROVIDER_TIMEOUT_S),
            "claude": Poller("claude", self.claude.update, CLAUDE_TIMEOUT_S),
        }

    @property
    def capabilities(self) -> set[str]:
        caps = (self.p.capabilities | self.transit.capabilities | self.github.capabilities
                | self.lights.capabilities | self.countdowns.capabilities | self.uptime.capabilities
                | self.claude.capabilities)
        if "media" in caps and art.available():
            caps.add("media.art")
        return caps

    def _trouble(self, part: str, error: BaseException | str | None) -> None:
        """Log a part going wrong (or recovering) once, not every second."""
        if error is None:
            if self._failing.pop(part, None) is not None:
                log.info("%s is working again", part)
            return
        text = error if isinstance(error, str) else f"{type(error).__name__}: {error}"
        if self._failing.get(part) != text:
            self._failing[part] = text
            log.warning("%s failed: %s", part, text)

    async def art_frame(self, payload: dict[str, Any]) -> bytes | None:
        """The cover to send when the track changes; None when the board already has it.

        Also works out the cover's accent colour (self._accent) from the same decode.
        """
        track = (payload.get("title"), payload.get("artist"))
        if track == self._art_for:
            return None
        self._art_for = track
        self._accent = None
        image = None
        if payload.get("title"):
            try:
                image = await asyncio.wait_for(self.p.media.artwork(), ART_TIMEOUT_S)
            except Exception as e:
                log.debug("cover unavailable: %s", e)
        encoded = None
        if image:
            try:
                encoded, self._accent = await asyncio.wait_for(asyncio.to_thread(art.process, image),
                                                               ART_TIMEOUT_S)
            except Exception as e:
                log.debug("cover decode failed: %s", e)
        return encoded or art.clear_frame()

    # ---- payloads ---------------------------------------------------------
    def stats_payload(self) -> dict[str, Any]:
        """Blocking: every stats source in turn (used by `bureau doctor`)."""
        data: dict[str, Any] = {}
        for sp in self.p.stats:
            if not sp.capabilities:
                continue
            part = f"stats ({type(sp).__name__})"
            try:
                data.update(sp.read())
                self._trouble(part, None)
            except Exception as e:     # one sensor source failing leaves the others alone
                self._trouble(part, e)
        return data

    async def stats_payload_async(self) -> dict[str, Any]:
        """Every stats source at once, each in its own thread with its own time limit.

        A source that is slow (ioreg, a wedged driver) or broken contributes its
        last good numbers, or nothing; the others are unaffected.
        """
        if self._stat_pollers is None:
            self._stat_pollers = [(sp, Poller(f"stats ({type(sp).__name__})", sp.read, STATS_READ_TIMEOUT_S))
                                  for sp in self.p.stats if sp.capabilities]

        async def one(i: int, poller: Poller) -> dict[str, Any]:
            try:
                self._stat_last[i] = await poller.poll()
                self._trouble(poller.name, None)
            except Exception as e:
                self._trouble(poller.name, e)
            return self._stat_last.get(i, {})

        data: dict[str, Any] = {}
        for part in await asyncio.gather(*(one(i, p) for i, (_, p) in enumerate(self._stat_pollers))):
            data.update(part)
        return data

    def config_payload(self) -> dict[str, Any]:
        return {
            "lang": self.config.lang,
            "shortcuts": [{"id": s.id, "label": s.label, "icon": s.icon}
                          for s in self.config.shortcuts],
        }

    # ---- actions from the board -------------------------------------------
    async def handle(self, msg: Message) -> None:
        """Acts on a message from the board. The board only ever names things: a
        shortcut or light by its id from the local config, or one of three media
        commands. Nothing it sends is run, opened or passed to a shell."""
        if msg.type != "action":
            log.debug("ignoring %s", msg.type)
            return
        kind, raw_id = msg.data.get("kind"), msg.data.get("id", "")
        if not isinstance(kind, str) or not isinstance(raw_id, (str, int)):
            log.warning("malformed action %s", _short(msg.data))
            return
        aid = str(raw_id)
        if kind == "media":
            if aid not in MEDIA_COMMANDS:
                log.warning("unknown media command %s", _short(aid))
                return
            await asyncio.wait_for(self.p.media.control(aid), ACTION_TIMEOUT_S)
            self._last_media = None  # force a fresh media message
        elif kind == "shortcut":
            s = self.config.shortcut(aid)
            if s is None:
                log.warning("board asked for unknown shortcut %s", _short(aid))
                return
            # Shortcuts can block briefly (launching apps), keep the loop free.
            await asyncio.wait_for(asyncio.to_thread(self.p.shortcuts.run, s), ACTION_TIMEOUT_S)
        elif kind == "light":
            await asyncio.wait_for(asyncio.to_thread(self.lights.handle, aid), ACTION_TIMEOUT_S)
            self._last_lights = None  # send the new state straight away
        elif kind == "alert":
            log.info("alert action %s", _short(aid))
        else:
            log.warning("unknown action kind %s", _short(kind))

    # ---- session ------------------------------------------------------------
    async def session(self, ws) -> None:
        hello = protocol.hello(self.config.token, __version__, self.p.os_name, self.capabilities)
        await ws.send(hello.encode())

        reply = protocol.decode(await asyncio.wait_for(ws.recv(), HELLO_TIMEOUT_S))
        if reply.type == "error":
            raise AuthError(f"{reply.data.get('code')}: {reply.data.get('message', '')}")
        if reply.type != "welcome":
            raise protocol.ProtocolError(f"expected welcome, got {reply.type}")
        log.info("connected to board (firmware %s)", reply.data.get("firmware", "?"))

        # A new connection: the board (maybe just restarted) has nothing yet.
        self._last_media = None
        self._last_lights = None
        self._art_for = None
        self._accent = None

        await ws.send(Message("config", self.config_payload()).encode())

        # Every loop below catches its own failures: only a dead connection
        # (ws.send raising) ends the session. That keeps the heartbeat, media
        # and the other tabs going whatever one integration does.

        async def stats_loop():
            loop = asyncio.get_running_loop()
            while True:
                started = loop.time()
                # Never raises, and returns within STATS_READ_TIMEOUT_S: the heartbeat is never late.
                await ws.send(Message("stats", await self.stats_payload_async()).encode())
                await asyncio.sleep(max(0.0, STATS_PERIOD_S - (loop.time() - started)))

        async def periodic(kind: str, period: float):
            failures = 0
            while True:
                try:
                    payload = await self._pollers[kind].poll()
                except Exception as e:      # timeout or a bug in the provider: back off, keep going
                    failures += 1
                    delay = min(period * 2 ** failures, max(period, MAX_BACKOFF_S))
                    self._trouble(kind, f"{type(e).__name__}: {e} (next try in {delay:.0f} s)")
                else:
                    failures, delay = 0, period
                    self._trouble(kind, None)
                    await ws.send(Message(kind, payload).encode())
                await asyncio.sleep(delay)

        with_art = "media.art" in self.capabilities

        async def media_loop():
            while True:
                try:
                    np = await asyncio.wait_for(self.p.media.now_playing(), MEDIA_TIMEOUT_S)
                    payload: dict[str, Any] | None = np.to_payload()
                    self._trouble("media", None)
                except Exception as e:
                    self._trouble("media", e)
                    payload = None
                if payload is not None:
                    cover = await self.art_frame(payload) if with_art else None
                    if self._accent and payload.get("title"):
                        payload["accent"] = self._accent
                    if payload != self._last_media:
                        await ws.send(Message("media", payload).encode())
                        self._last_media = payload
                    if cover is not None:
                        await ws.send(cover)   # bytes: goes out as a binary frame
                await asyncio.sleep(MEDIA_PERIOD_S)

        async def lights_loop():
            try:
                self.lights.start()
            except Exception as e:
                self._trouble("lights", e)
            while True:
                try:
                    payload = self.lights.payload()
                except Exception as e:
                    self._trouble("lights", e)
                    payload = self._last_lights
                if payload is not None and payload != self._last_lights:
                    await ws.send(Message("lights", payload).encode())
                    self._last_lights = payload
                # Short naps, so a tap's result goes out without waiting a full second.
                for _ in range(int(LIGHTS_PERIOD_S / 0.1)):
                    if self._last_lights is None:
                        break
                    await asyncio.sleep(0.1)

        async def claude_loop():
            # Local files only, so every second; update() returns None when there's nothing new.
            self.claude.resend()
            while True:
                try:
                    payload = await self._pollers["claude"].poll()
                    self._trouble("claude", None)
                except Exception as e:
                    self._trouble("claude", e)
                    payload = None
                if payload is not None:
                    await ws.send(Message("claude", payload).encode())
                await asyncio.sleep(CLAUDE_PERIOD_S)

        async def recv_loop():
            async for raw in ws:
                try:
                    await self.handle(protocol.decode(raw))
                except protocol.ProtocolError as e:
                    log.warning("bad message from board: %s", e)
                except Exception as e:     # an action that failed must not drop the connection
                    log.warning("action failed: %s: %s", type(e).__name__, e)

        tasks = [stats_loop(), recv_loop()]
        if "media" in self.p.capabilities:
            tasks.append(media_loop())
        if "transit" in self.capabilities:
            tasks.append(periodic("transit", TRANSIT_PERIOD_S))
        if "github" in self.capabilities:
            tasks.append(periodic("github", GITHUB_PERIOD_S))
        if "countdowns" in self.capabilities:
            tasks.append(periodic("countdowns", COUNTDOWNS_PERIOD_S))
        if "uptime" in self.capabilities:
            tasks.append(periodic("uptime", UPTIME_PERIOD_S))
        if "lights" in self.capabilities:
            tasks.append(lights_loop())
        if "claude" in self.capabilities:
            tasks.append(claude_loop())
        async with asyncio.TaskGroup() as tg:
            for t in tasks:
                tg.create_task(t)

    async def run(self, once: bool = False) -> None:
        """Connect, and keep reconnecting with backoff. `once` is for tests."""
        delay = 1.0
        while True:
            auth_failed: AuthError | None = None
            try:
                log.info("connecting to %s", self.config.url)
                async with websockets.connect(self.config.url, open_timeout=5) as ws:
                    delay = 1.0
                    await self.session(ws)
            except* AuthError as eg:
                auth_failed = eg.exceptions[0]
                log.error("board rejected us (%s). Check the token: `bureau set-token`",
                          auth_failed)
                delay = 30.0
            except* (OSError, ConnectionClosed, TimeoutError, protocol.ProtocolError) as eg:
                log.warning("connection lost: %s", eg.exceptions[0])
            except* Exception as eg:
                # A bug somewhere: log it and reconnect instead of exiting.
                log.error("session crashed, reconnecting", exc_info=eg.exceptions[0])
            if once:
                if auth_failed:
                    raise auth_failed
                return
            await asyncio.sleep(delay)
            delay = min(delay * 2, 30.0)
