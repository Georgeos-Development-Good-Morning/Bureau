"""The companion's main loop. No OS-specific code in here."""

from __future__ import annotations

import asyncio
import logging
from typing import Any

import websockets
from websockets.exceptions import ConnectionClosed

from . import __version__, art, protocol
from .config import Config
from .protocol import Message
from .providers import Providers
from .providers.common.claude_code import ClaudeCode
from .providers.common.countdowns import Countdowns
from .providers.common.github import Github
from .providers.common.lights import Lights
from .providers.common.transit_stm import StmTransit
from .providers.common.uptime import Uptime

log = logging.getLogger(__name__)

STATS_PERIOD_S = 1.0
MEDIA_PERIOD_S = 1.0
TRANSIT_PERIOD_S = 60.0
GITHUB_PERIOD_S = 300.0
LIGHTS_PERIOD_S = 1.0
COUNTDOWNS_PERIOD_S = 600.0
UPTIME_PERIOD_S = 60.0
CLAUDE_PERIOD_S = 1.0
HELLO_TIMEOUT_S = 5.0


class AuthError(RuntimeError):
    pass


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
        self.claude = ClaudeCode(config.claude)
        self._art_for: tuple | None = None   # the track whose cover the board has

    @property
    def capabilities(self) -> set[str]:
        caps = (self.p.capabilities | self.transit.capabilities | self.github.capabilities
                | self.lights.capabilities | self.countdowns.capabilities | self.uptime.capabilities
                | self.claude.capabilities)
        if "media" in caps and art.available():
            caps.add("media.art")
        return caps

    async def art_frame(self, payload: dict[str, Any]) -> bytes | None:
        """The cover to send when the track changes; None when the board already has it."""
        track = (payload.get("title"), payload.get("artist"))
        if track == self._art_for:
            return None
        self._art_for = track
        image = await self.p.media.artwork() if payload.get("title") else None
        encoded = await asyncio.to_thread(art.encode, image) if image else None
        return encoded or art.clear_frame()

    # ---- payloads ---------------------------------------------------------
    def stats_payload(self) -> dict[str, Any]:
        data: dict[str, Any] = {}
        for sp in self.p.stats:
            if sp.capabilities:
                data.update(sp.read())
        return data

    def config_payload(self) -> dict[str, Any]:
        return {
            "lang": self.config.lang,
            "shortcuts": [{"id": s.id, "label": s.label, "icon": s.icon}
                          for s in self.config.shortcuts],
        }

    # ---- actions from the board -------------------------------------------
    async def handle(self, msg: Message) -> None:
        if msg.type != "action":
            log.debug("ignoring %s", msg.type)
            return
        kind, aid = msg.data.get("kind"), str(msg.data.get("id", ""))
        if kind == "media":
            await self.p.media.control(aid)
            self._last_media = None  # force a fresh media message
        elif kind == "shortcut":
            s = self.config.shortcut(aid)
            if s is None:
                log.warning("board asked for unknown shortcut %r", aid)
                return
            # Shortcuts can block briefly (launching apps), keep the loop free.
            await asyncio.to_thread(self.p.shortcuts.run, s)
        elif kind == "light":
            await asyncio.to_thread(self.lights.handle, aid)
            self._last_lights = None  # send the new state straight away
        elif kind == "alert":
            log.info("alert action %s", aid)
        else:
            log.warning("unknown action kind %r", kind)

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

        await ws.send(Message("config", self.config_payload()).encode())

        async def stats_loop():
            while True:
                await ws.send(Message("stats", self.stats_payload()).encode())
                await asyncio.sleep(STATS_PERIOD_S)

        async def periodic(kind: str, read, period: float):
            while True:
                payload = await asyncio.to_thread(read)   # network: keep it off the event loop
                await ws.send(Message(kind, payload).encode())
                await asyncio.sleep(period)

        with_art = "media.art" in self.capabilities
        self._art_for = None   # a new connection: the board has no cover yet

        async def media_loop():
            while True:
                payload = (await self.p.media.now_playing()).to_payload()
                if payload != self._last_media:
                    await ws.send(Message("media", payload).encode())
                    self._last_media = payload
                if with_art and (cover := await self.art_frame(payload)) is not None:
                    await ws.send(cover)   # bytes: goes out as a binary frame
                await asyncio.sleep(MEDIA_PERIOD_S)

        async def transit_loop():
            while True:
                # Network calls: keep them off the event loop.
                payload = await asyncio.to_thread(self.transit.read)
                await ws.send(Message("transit", payload).encode())
                await asyncio.sleep(TRANSIT_PERIOD_S)

        async def github_loop():
            while True:
                payload = await asyncio.to_thread(self.github.read)
                await ws.send(Message("github", payload).encode())
                await asyncio.sleep(GITHUB_PERIOD_S)

        async def lights_loop():
            self.lights.start()
            while True:
                payload = self.lights.payload()
                if payload != self._last_lights:
                    await ws.send(Message("lights", payload).encode())
                    self._last_lights = payload
                # Short naps, so a tap's result goes out without waiting a full second.
                for _ in range(int(LIGHTS_PERIOD_S / 0.1)):
                    if self._last_lights is None:
                        break
                    await asyncio.sleep(0.1)

        async def claude_loop():
            # Hooks arrive at any time; the board hears about a change within a second.
            # The minutes in the payload also make it change, so it stays fresh.
            last = None
            while True:
                payload = self.claude.payload()
                if payload != last:
                    await ws.send(Message("claude", payload).encode())
                    last = payload
                await asyncio.sleep(CLAUDE_PERIOD_S)

        async def recv_loop():
            async for raw in ws:
                try:
                    await self.handle(protocol.decode(raw))
                except protocol.ProtocolError as e:
                    log.warning("bad message from board: %s", e)

        tasks = [stats_loop(), recv_loop()]
        if "media" in self.p.capabilities:
            tasks.append(media_loop())
        if "transit" in self.capabilities:
            tasks.append(transit_loop())
        if "github" in self.capabilities:
            tasks.append(github_loop())
        if "countdowns" in self.capabilities:
            tasks.append(periodic("countdowns", self.countdowns.read, COUNTDOWNS_PERIOD_S))
        if "uptime" in self.capabilities:
            tasks.append(periodic("uptime", self.uptime.read, UPTIME_PERIOD_S))
        if "claude" in self.capabilities:
            tasks.append(claude_loop())
        if "lights" in self.capabilities:
            self._last_lights = None
            tasks.append(lights_loop())
        async with asyncio.TaskGroup() as tg:
            for t in tasks:
                tg.create_task(t)

    async def run(self, once: bool = False) -> None:
        """Connect, and keep reconnecting with backoff. `once` is for tests."""
        # Listens for Claude Code even while the board is away, so nothing is missed.
        await self.claude.start()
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
            if once:
                if auth_failed:
                    raise auth_failed
                return
            await asyncio.sleep(delay)
            delay = min(delay * 2, 30.0)
