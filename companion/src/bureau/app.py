"""The companion's main loop. No OS-specific code in here."""

from __future__ import annotations

import asyncio
import collections
import functools
import json
import logging
import os
import re
import ssl
import time
from pathlib import Path
from typing import Any, Callable

import websockets
from websockets.exceptions import ConnectionClosed

from . import __version__, art, protocol, tls
from .claude_hook import session_id8
from .config import Config
from .cover import Cover
from .providers.common.lyrics import Lyrics
from .feeds import (COUNTDOWNS_PERIOD_S, GITHUB_PERIOD_S, TRANSIT_PERIOD_S, UPTIME_PERIOD_S, ClaudeFeed, Feed,
                    FeedRunner, LightsFeed, LyricsFeed, MediaFeed, PolledFeed, StatsFeed, Troubles)
from .pairing import computer_name
from .protocol import Message, clip_utf8, printable
from .providers import Providers
from .providers.base import ActionError
from .providers.common import omp_usage
from .providers.common.claude import ClaudeTracker
from .providers.common.claude_tokens import TokenStats
from .providers.common.countdowns import Countdowns
from .providers.common.github import Github
from .providers.common import lights as lights_mod
from .providers.common.govee_cloud import GoveeCloud
from .providers.common.lights import Lights
from .providers.common.transit_app import TransitApp
from .providers.common.transit_stm import StmTransit
from .providers.common.uptime import Uptime
from .updates import Updater

log = logging.getLogger(__name__)

MEDIA_COMMANDS = frozenset({"play_pause", "next", "prev"})
# "seek:<seconds>" and "volume:<0-100>": ASCII digits only (str.isdigit() accepts "²").
MEDIA_VALUE = re.compile(r"^(seek|volume):([0-9]{1,6})$", re.ASCII)
ERROR_MAX_BYTES = 40     # `action_result.error`
RESULT_ID_MAX = 64       # longer ids get no result (the board never sends them)
SHORTCUT_GAP_S = 1.0     # one launch per shortcut per second, whoever asks (a real tap never needs more)
SHORTCUT_BURST = 5       # and at most this many launches, all shortcuts together...
SHORTCUT_BURST_S = 10.0  # ...in this many seconds (something cycling through every id is no person)

# Name lookup, connection and WebSocket handshake together. The first lookup of bureau.local
# after a start has taken 5.6 s on Windows (mDNS after DNS gave up): a 5 s limit lost every
# first try to it.
CONNECT_TIMEOUT_S = 10.0
HELLO_TIMEOUT_S = 5.0

STABLE_SESSION_S = 30.0             # a session this long counts as a good connection (backoff resets)
ACTION_TIMEOUT_S = 10.0
ALERT_GAP_S = 20.0                  # lights turn red at most this often, however many sessions ask


class AuthError(RuntimeError):
    pass


BUSY_RETRY_S = 10.0   # while another companion has the board: how often to look again


class BoardBusy(RuntimeError):
    """Another companion has the board: it took over (`replaced`) or keeps it (`busy`)."""

    def __init__(self, code: str, by: str) -> None:
        super().__init__(code)
        self.code = code
        self.by = by

    def describe(self) -> str:
        who = f"another companion (on {self.by})" if self.by else "another companion"
        verb = "took over" if self.code == "replaced" else "is using"
        return f"{who} {verb} the board"


def _board_busy(msg: Message) -> BoardBusy | None:
    if msg.type == "error" and msg.data.get("code") in ("replaced", "busy"):
        by = msg.data.get("by")
        # The name comes from another machine's companion: printable and short only.
        by = re.sub(r"[^\w .\-']", "", by)[:31] if isinstance(by, str) else ""
        return BoardBusy(str(msg.data["code"]), by)
    return None


def _short(value: Any, n: int = 64) -> str:
    text = repr(value)
    return text if len(text) <= n else text[:n] + "…"


def action_error(e: BaseException) -> str:
    """A short, standard reason for the board (PROTOCOL.md, `action_result`).

    Never the exception's own text: that can hold a path or a command line from the
    config (a token in a URL, say). ActionError messages are written for the board.
    """
    if isinstance(e, ActionError):
        return clip_utf8(str(e) or "failed", ERROR_MAX_BYTES)
    if isinstance(e, (TimeoutError, asyncio.TimeoutError)):
        return "timed out"
    if isinstance(e, FileNotFoundError):
        return "not found"
    if isinstance(e, PermissionError):
        return "permission denied"
    if isinstance(e, NotImplementedError):
        return "not supported"
    return "failed"


def _diag_number(value: Any, low: int, high: int) -> int | None:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or value != value:
        return None
    if not low <= value <= high:
        return None
    return int(value)


def clean_diag(data: dict[str, Any]) -> dict[str, Any]:
    """The known fields of a board's `diag`, checked; anything else is dropped."""
    out: dict[str, Any] = {}
    for key in ("firmware", "reset_reason"):
        if isinstance(data.get(key), str):
            out[key] = printable(data[key], 32)
    for key, low, high in (("uptime_s", 0, 2**32), ("lv_objects", 0, 10**6),
                           ("rssi", -127, 0), ("httpd_stack_free", 0, 10**6)):
        n = _diag_number(data.get(key), low, high)
        if n is not None:
            out[key] = n
    heap = data.get("heap")
    if isinstance(heap, dict):
        clean = {k: n for k in ("internal_free", "internal_min_free", "internal_largest",
                                "psram_free", "psram_min_free")
                 if (n := _diag_number(heap.get(k), 0, 2**32)) is not None}
        if clean:
            out["heap"] = clean
    return out


class Companion:
    def __init__(self, config: Config, providers: Providers,
                 token_source: Callable[[], str] | None = None) -> None:
        self.config = config
        # Where a new token can be read after the board refuses ours (`bureau run`: the
        # keychain, so `bureau pair` run meanwhile takes effect without a restart).
        self._token_source = token_source
        self.p = providers
        self._trouble = Troubles(log)        # what last went wrong per part, to log changes only
        # One source for the Transit tab: the Transit app's API when it is set up, else the STM's.
        ta = config.transit_app
        self.transit = TransitApp(ta) if ta.api_key and ta.stops else StmTransit(config.transit)
        self.github = Github(config.github)
        runner = providers.shortcuts
        self.lights = Lights(config.lights,
                             runner.run_apple_shortcut if runner.has_apple_shortcuts else None,
                             cloud=GoveeCloud(config.govee_api_key) if config.govee_api_key else None)
        self.countdowns = Countdowns(config.countdowns)
        self.uptime = Uptime(config.sites)
        omp = omp_usage.find_omp() if config.claude.omp_usage else None
        self.claude = ClaudeTracker(config.claude,
                                    usage_source=functools.partial(omp_usage.read_usage, omp) if omp else None,
                                    tokens=TokenStats() if config.claude.enabled and config.claude.token_stats else None)
        self.cover = Cover(lambda: self.p.media.artwork())   # the album cover the board has
        self.last_diag: dict[str, Any] | None = None   # the board's last `diag`
        self.board_firmware: str | None = None         # its firmware version, from `welcome`
        self.updater = Updater(config.host, config.port, config.token, repo=config.updates.repo,
                               cert=config.board_cert, tls_port=config.tls_port,
                               github_token=config.github.token, interval_h=config.updates.interval_h,
                               computer=clip_utf8(computer_name(), 31))
        self._yielding: BoardBusy | None = None   # set while another companion has the board
        # What the tray icon shows: "connecting" | "connected" | "busy" | "error", and a short why.
        self.state = "connecting"
        self.state_detail = ""
        self.on_state: Callable[[str, str], None] | None = None   # called from the loop's thread
        self._alert_at = float("-inf")     # when the lights last changed colour for a session
        self._alerting: asyncio.Future | None = None
        self._usage_pending = False        # the 90 % red is still to show (the lights were busy)
        self._shortcut_at: dict[str, float] = {}   # when each shortcut was last launched
        self._show_at = float("-inf")      # when a session's window was last brought to the front
        self._launches: collections.deque[float] = collections.deque()   # every launch in the last window
        # Everything sent to the board, in the order the session starts it (feeds.py). A feed
        # runs when it has its capability; `bureau doctor` shows a sample of each.
        self.media_feed = MediaFeed(providers.media, self.cover)
        self.lights_feed = LightsFeed(self.lights)
        self.feeds: list[Feed] = [
            StatsFeed(providers.stats, self._trouble),
            self.media_feed,
            LyricsFeed(self.media_feed, Lyrics(config.lyrics)),
            PolledFeed("transit", TRANSIT_PERIOD_S, self.transit),
            PolledFeed("github", GITHUB_PERIOD_S, self.github),
            PolledFeed("countdowns", COUNTDOWNS_PERIOD_S, self.countdowns),
            PolledFeed("uptime", UPTIME_PERIOD_S, self.uptime),
            self.lights_feed,
            ClaudeFeed(self.claude, self._light_alert),
        ]

    def set_state(self, state: str, detail: str = "") -> None:
        if (state, detail) == (self.state, self.state_detail):
            return
        self.state, self.state_detail = state, detail
        if self.on_state:
            try:
                self.on_state(state, detail)
            except Exception:       # a broken listener must never drop the connection
                log.debug("on_state listener failed", exc_info=True)

    @property
    def capabilities(self) -> set[str]:
        caps = self.p.capabilities
        for feed in self.feeds:
            caps |= feed.capabilities
        if "media" in caps and art.available():
            caps.add("media.art")
        return caps

    def active_feeds(self) -> list[Feed]:
        """The feeds this machine and config switch on: what a session runs."""
        return [f for f in self.feeds if f.active]

    # ---- payloads ---------------------------------------------------------
    def config_payload(self) -> dict[str, Any]:
        return {
            "shortcuts": [{"id": s.id, "label": s.label, "icon": s.icon}
                          for s in self.config.shortcuts],
        }

    # ---- actions from the board -------------------------------------------
    async def handle(self, msg: Message) -> Message | None:
        """Acts on a message from the board; returns the reply to send, if any.

        The board only ever names things: a shortcut or light by its id from the local
        config, a media command, or a number to seek / set the volume to (checked here).
        Nothing it sends is run, opened or passed to a shell.

        Shortcut, light and media actions get an `action_result` back. For shortcuts
        ok means "started" (the launch didn't fail), never "finished".
        """
        if msg.type == "diag":
            self.on_diag(msg.data)
            return None
        if msg.type != "action":
            log.debug("ignoring %s", msg.type)
            return None
        kind, raw_id = msg.data.get("kind"), msg.data.get("id", "")
        if not isinstance(kind, str) or not isinstance(raw_id, (str, int)) or isinstance(raw_id, bool):
            log.warning("malformed action %s", _short(msg.data))
            return None
        aid = str(raw_id)
        if kind not in ("media", "shortcut", "light", "agent"):
            if kind == "alert":
                log.info("alert action %s", _short(aid))
            else:
                log.warning("unknown action kind %s", _short(kind))
            return None
        try:
            await self._act(kind, aid)
        except Exception as e:      # a failed action is reported; it never drops the connection
            reason = action_error(e)
            log.warning("%s action %s failed: %s (%s)", kind, _short(aid), reason, type(e).__name__)
            ok, error = False, reason
        else:
            ok, error = True, None
        if len(aid) > RESULT_ID_MAX:
            return None             # not something this board sent; don't echo it back
        data: dict[str, Any] = {"id": aid, "kind": kind, "ok": ok}
        if error:
            data["error"] = error
        return Message("action_result", data)

    async def _act(self, kind: str, aid: str) -> None:
        if kind == "media":
            await self._media_action(aid)
            self.media_feed.refresh()  # force a fresh media message
        elif kind == "shortcut":
            s = self.config.shortcut(aid)
            if s is None:
                log.warning("board asked for unknown shortcut %s", _short(aid))
                raise ActionError("unknown id")
            now = time.monotonic()
            if now - self._shortcut_at.get(aid, -SHORTCUT_GAP_S) < SHORTCUT_GAP_S:
                raise ActionError("too soon")
            while self._launches and now - self._launches[0] >= SHORTCUT_BURST_S:
                self._launches.popleft()
            if len(self._launches) >= SHORTCUT_BURST:   # many ids in turn: not someone tapping
                raise ActionError("too soon")
            self._shortcut_at[aid] = now
            self._launches.append(now)
            # Shortcuts can block briefly (launching apps), keep the loop free.
            await asyncio.wait_for(asyncio.to_thread(self.p.shortcuts.run, s), ACTION_TIMEOUT_S)
        elif kind == "agent":
            verb, _, sid = aid.partition(":")
            if verb != "show" or session_id8(sid) != sid:    # only `show:<8 hex>` is a thing
                log.warning("unknown agent action %s", _short(aid))
                raise ActionError("unknown id")
            now = time.monotonic()
            if now - self._show_at < SHORTCUT_GAP_S:
                raise ActionError("too soon")
            self._show_at = now
            # The tracker looks the session up in what its own hooks recorded; an id it doesn't
            # know is refused, and the window is found from process ids it wrote, not from the board.
            await asyncio.wait_for(asyncio.to_thread(self.claude.show, sid), ACTION_TIMEOUT_S)
        elif kind == "light":
            reason = await asyncio.wait_for(asyncio.to_thread(self.lights.handle, aid), ACTION_TIMEOUT_S)
            self.lights_feed.refresh()  # send the new state straight away
            if reason:
                raise ActionError(reason)

    async def _media_action(self, aid: str) -> None:
        if aid in MEDIA_COMMANDS:
            await asyncio.wait_for(self.p.media.control(aid), ACTION_TIMEOUT_S)
            return
        m = MEDIA_VALUE.match(aid)
        if not m:
            log.warning("unknown media command %s", _short(aid))
            raise ActionError("unknown id")
        verb, value = m.group(1), int(m.group(2))
        now = self.media_feed.now
        if verb == "seek":
            duration = now.get("duration_s")
            if not now.get("can_seek") or not isinstance(duration, int) or duration <= 0:
                raise ActionError("not supported")
            if value > duration:
                raise ActionError("out of range")
            await asyncio.wait_for(self.p.media.seek(value), ACTION_TIMEOUT_S)
        else:
            if not now.get("can_volume"):
                raise ActionError("not supported")
            if value > 100:
                raise ActionError("out of range")
            await asyncio.wait_for(self.p.media.set_volume(value), ACTION_TIMEOUT_S)

    # ---- diagnostics from the board ------------------------------------------
    def diag_path(self) -> Path:
        from .board_info import diag_path

        return diag_path()

    def on_diag(self, data: dict[str, Any]) -> None:
        """Keeps the board's last `diag` and writes it where `bureau board-info` reads it."""
        diag = clean_diag(data)
        if not diag:
            return
        diag["received_at"] = int(time.time())
        self.last_diag = diag
        log.debug("board diag %s", json.dumps(diag, separators=(",", ":")))
        self.cover.signal(diag.get("rssi"))
        path = self.diag_path()
        try:
            path.parent.mkdir(parents=True, exist_ok=True)
            tmp = path.with_suffix(".tmp")
            tmp.write_text(json.dumps(diag, indent=2) + "\n", encoding="utf-8")
            os.replace(tmp, path)
        except OSError as e:
            self._trouble("board diag", e)

    # ---- session ------------------------------------------------------------
    async def session(self, ws) -> None:
        hello = protocol.hello(self.config.token, __version__, self.p.os_name, self.capabilities,
                               computer=clip_utf8(computer_name(), 31), yield_=self._yielding is not None)
        await ws.send(hello.encode())

        reply = protocol.decode(await asyncio.wait_for(ws.recv(), HELLO_TIMEOUT_S))
        if busy := _board_busy(reply):
            raise busy
        if reply.type == "error":
            raise AuthError(f"{printable(reply.data.get('code'), 40)}: {printable(reply.data.get('message', ''), 120)}")
        if reply.type != "welcome":
            raise protocol.ProtocolError(f"expected welcome, got {printable(reply.type, 32)}")
        if self._yielding:
            log.info("the other companion stopped; this one has the board again")
            self._yielding = None
        log.info("connected to board (firmware %s)", printable(reply.data.get("firmware", "?"), 32))
        self.set_state("connected", f"firmware {printable(reply.data.get('firmware', '?'), 32)}")
        welcome = reply.data
        fw = welcome.get("firmware")
        self.board_firmware = printable(fw, 32) if isinstance(fw, str) else None

        await ws.send(Message("config", self.config_payload()).encode())

        async def recv_loop():
            async for raw in ws:
                try:
                    msg = protocol.decode(raw)
                except protocol.ProtocolError as e:
                    log.warning("bad message from board: %s", e)
                    continue
                if busy := _board_busy(msg):
                    raise busy                 # the board closes the connection next
                try:
                    reply = await self.handle(msg)
                except protocol.ProtocolError as e:
                    log.warning("bad message from board: %s", e)
                    continue
                except Exception as e:     # a bug in handling must not drop the connection
                    log.warning("action failed: %s: %s", type(e).__name__, e)
                    continue
                if reply is not None:
                    await ws.send(reply.encode())

        # Each feed keeps its own failures to itself (FeedRunner): only a dead connection
        # (ws.send raising) ends the session.
        runner = FeedRunner(ws.send, self._trouble)
        async with asyncio.TaskGroup() as tg:
            tg.create_task(recv_loop())
            for feed in self.active_feeds():
                tg.create_task(runner.run(feed, welcome))
            if self.config.updates.firmware:
                tg.create_task(self._firmware_updates())

    async def _firmware_updates(self) -> None:
        """Looks for newer firmware on GitHub now and then and offers it to the board (updates.py).
        The board's own question decides; a failure here never ends the session."""
        # The token may have changed since this companion started (`bureau pair` meanwhile).
        self.updater.token = self.config.token
        try:
            await self.updater.run(lambda: self.board_firmware)
        except asyncio.CancelledError:
            raise
        except Exception as e:
            self._trouble("firmware updates", e)

    def _light_alert(self, alerts: list[tuple[str, str]], usage_hit: bool = False) -> None:
        """The `flash_lights` turn a colour for a few seconds, then back to their own (Lights.alert,
        in a worker thread so nothing else waits): orange when a session starts needing you, red
        when the current session's usage reaches `usage_alert_pct` (that one waits its turn
        rather than being dropped: it comes once per 5-hour window)."""
        ids = list(self.config.claude.flash_lights)
        if not ids or not self.lights.lights:
            return
        self._usage_pending = self._usage_pending or usage_hit
        if self._alerting and not self._alerting.done():
            return
        now = time.monotonic()
        if self._usage_pending:
            self._usage_pending = False
            rgb, why = lights_mod.USAGE_RGB, f"the current session is at {self.config.claude.usage_alert_pct} %"
        elif alerts and now - self._alert_at >= ALERT_GAP_S:
            rgb, why = lights_mod.ALERT_RGB, "an agent session needs you"
        else:
            return
        self._alert_at = now

        async def go() -> None:
            try:
                done = await asyncio.to_thread(self.lights.alert, ids, rgb)
                log.info("lights %s changed colour: %s", ", ".join(done) or "(none could)", why)
            except Exception as e:      # the lights are a nicety: never let them hurt the session
                self._trouble("light alert", e)

        self._alerting = asyncio.ensure_future(go())

    def _tls_args(self) -> dict[str, Any]:
        """websockets.connect() arguments for wss:// to a paired board (none for plain ws://)."""
        if not self.config.board_cert:
            return {}
        return {"ssl": tls.board_context(self.config.board_cert), "server_hostname": tls.SERVER_NAME}

    def _reload_token(self) -> bool:
        """After the board refused our token: True if the token source now has another one
        (`bureau pair` ran while this companion was running), which is used from now on."""
        if self._token_source is None:
            return False
        try:
            fresh = self._token_source()
        except Exception as e:
            log.debug("couldn't read the token again: %s", e)
            return False
        if not fresh or fresh == self.config.token:
            return False
        from . import redact

        redact.install([fresh])   # kept out of the logs like the first one
        self.config.token = fresh
        return True

    async def run(self, once: bool = False) -> None:
        """Connect, and keep reconnecting with backoff. `once` is for tests."""
        delay = 1.0
        while True:
            auth_failed: AuthError | None = None
            busy_now = False
            up_since: float | None = None
            try:
                # Quiet while waiting for another companion: one line when it starts, one when it ends.
                log.log(logging.DEBUG if self._yielding else logging.INFO, "connecting to %s", self.config.url)
                if not self._yielding and self.state != "error":
                    self.set_state("connecting", "")
                # proxy=None: the board is on the LAN, and `hello` carries its token. The system's
                # proxy must never be handed that (websockets uses one by default). With the board's
                # certificate saved, wss:// trusting that certificate alone (tls.py).
                async with websockets.connect(self.config.url, open_timeout=CONNECT_TIMEOUT_S,
                                              proxy=None, **self._tls_args()) as ws:
                    up_since = time.monotonic()
                    await self.session(ws)
            except* BoardBusy as eg:
                busy = eg.exceptions[0]
                if not self._yielding or self._yielding.by != busy.by:
                    log.warning("%s; waiting, and trying again every %g s. Two companions on one board "
                                "keep replacing each other: stop one (`bureau autostart --status`).",
                                busy.describe(), BUSY_RETRY_S)
                self._yielding = busy
                busy_now = True
                self.set_state("busy", busy.describe())
            except* AuthError as eg:
                auth_failed = eg.exceptions[0]
                self._yielding = None   # a different problem now: stop deferring to another companion
                self.set_state("error", "the board rejected this computer; pair again")
                if self._reload_token():
                    log.info("board rejected the old token; the keychain has a new one (paired again?): retrying")
                    delay = 1.0
                else:
                    log.error("board rejected us (%s). Pair again with `bureau pair` (or check `bureau set-token`)",
                              auth_failed)
                    delay = 30.0
            except* ssl.SSLCertVerificationError as eg:
                # Not the board this computer paired with: a new identity on the board, or something
                # in between. Never falls back to plaintext; says so, and keeps trying slowly.
                self._yielding = None
                self.set_state("error", "the board's certificate changed; pair again")
                log.error("%s (%s)", tls.CHANGED_HINT, eg.exceptions[0])
                delay = 30.0
            except* (OSError, ConnectionClosed, TimeoutError, protocol.ProtocolError) as eg:
                if not busy_now:   # the close that follows `replaced` is already explained
                    # While waiting for another companion, a failed retry is expected: keep quiet.
                    log.log(logging.DEBUG if self._yielding else logging.WARNING,
                            "connection lost: %s", eg.exceptions[0])
            except* Exception as eg:
                # A bug somewhere: log it and reconnect instead of exiting.
                log.error("session crashed, reconnecting", exc_info=eg.exceptions[0])
            if up_since is not None and time.monotonic() - up_since >= STABLE_SESSION_S:
                delay = 1.0     # it was a real connection; a board that accepts and drops keeps backing off
            if once:
                if auth_failed:
                    raise auth_failed
                if busy_now and self._yielding:
                    raise self._yielding   # the board was never ours: not a success
                return
            if busy_now:
                await asyncio.sleep(BUSY_RETRY_S)   # steady: be back soon after the other one stops
                delay = 1.0
                continue
            await asyncio.sleep(delay)
            delay = min(delay * 2, 30.0)
