"""The companion's main loop. No OS-specific code in here."""

from __future__ import annotations

import asyncio
import logging
from typing import Any

import websockets
from websockets.exceptions import ConnectionClosed

from . import __version__, protocol
from .config import Config
from .protocol import Message
from .providers import Providers
from .providers.common.transit_stm import StmTransit

log = logging.getLogger(__name__)

STATS_PERIOD_S = 1.0
MEDIA_PERIOD_S = 1.0
TRANSIT_PERIOD_S = 60.0
HELLO_TIMEOUT_S = 5.0


class AuthError(RuntimeError):
    pass


class Companion:
    def __init__(self, config: Config, providers: Providers) -> None:
        self.config = config
        self.p = providers
        self._last_media: dict[str, Any] | None = None
        self.transit = StmTransit(config.transit)

    @property
    def capabilities(self) -> set[str]:
        return self.p.capabilities | self.transit.capabilities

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

        async def media_loop():
            while True:
                payload = (await self.p.media.now_playing()).to_payload()
                if payload != self._last_media:
                    await ws.send(Message("media", payload).encode())
                    self._last_media = payload
                await asyncio.sleep(MEDIA_PERIOD_S)

        async def transit_loop():
            while True:
                # Network calls: keep them off the event loop.
                payload = await asyncio.to_thread(self.transit.read)
                await ws.send(Message("transit", payload).encode())
                await asyncio.sleep(TRANSIT_PERIOD_S)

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
            if once:
                if auth_failed:
                    raise auth_failed
                return
            await asyncio.sleep(delay)
            delay = min(delay * 2, 30.0)
