"""The companion's main loop. No OS-specific code in here."""

from __future__ import annotations

import asyncio
import collections
import functools
import json
import logging
import re
import ssl
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable

import websockets
from websockets.exceptions import ConnectionClosed

from . import __version__, art, protocol, redact, tls
from .board import AuthError, BoardBusy, BoardLink
from .claude_hook import session_id8
from .config import Config
from .cover import Cover
from .providers.common.lyrics import Lyrics
from .feeds import (COUNTDOWNS_PERIOD_S, GITHUB_PERIOD_S, TRANSIT_PERIOD_S, UPTIME_PERIOD_S, ClaudeFeed, Feed,
                    FeedRunner, LightsFeed, LyricsFeed, MediaFeed, PolledFeed, StatsFeed, Troubles)
from .pairing import computer_name
from .paths import atomic_write_text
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


BUSY_RETRY_S = 10.0   # while another companion has the board: how often to look again
BACKOFF_START_S = 1.0
BACKOFF_MAX_S = 30.0
REFUSED_RETRY_S = 30.0   # after the board refused our token or its certificate changed


# ---- the reconnect policy ---------------------------------------------------------------------
# What the loop does after each connection attempt, as a pure function (no sockets, no clock):
# how long to wait, what the tray shows, how loudly to log, whether to keep deferring to
# another companion. `Companion.run` only carries it out.

@dataclass(frozen=True)
class Step:
    """What to do after one attempt. `state` None leaves the tray as it is; `log_level` None
    logs nothing for this outcome (the loop adds the wording); `delay` is the backoff for the
    attempt after the next one."""
    state: str | None
    detail: str
    sleep_s: float
    delay: float
    log_level: int | None
    keep_yielding: bool


def connecting(yielding: bool, state: str) -> tuple[int, bool]:
    """Before an attempt: (level of the "connecting" line, whether the tray shows "connecting").
    Quiet while waiting for another companion; an error stays on show until something changes."""
    return (logging.DEBUG if yielding else logging.INFO), (not yielding and state != "error")


def next_step(outcome: str, delay: float, session_s: float | None, yielding: bool, *,
              detail: str = "", credentials_changed: bool = False) -> Step:
    """`outcome`: "closed" (a session that ended quietly), "busy" (another companion has the
    board; `detail` says who), "auth" (our token was refused; `credentials_changed`: a new one is
    available), "certificate" (not the board we paired with), "lost" (the connection failed or
    dropped) or "crashed" (a bug). `delay`: the current backoff; `session_s`: how long the
    session was up, None if it never was."""
    state, text, level, keep = None, "", None, yielding
    if outcome == "busy":
        # Steady: be back soon after the other one stops.
        return Step("busy", detail, BUSY_RETRY_S, BACKOFF_START_S, logging.WARNING, True)
    if outcome == "auth":
        keep = False   # a different problem now: stop deferring to another companion
        state, text = "error", "the board rejected this computer; pair again"
        level, delay = (logging.INFO, BACKOFF_START_S) if credentials_changed else (logging.ERROR, REFUSED_RETRY_S)
    elif outcome == "certificate":
        # Never falls back to plaintext; says so, and keeps trying slowly.
        keep = False
        state, text = "error", "the board's certificate changed; pair again"
        level, delay = logging.ERROR, REFUSED_RETRY_S
    elif outcome == "lost":
        # While waiting for another companion, a failed retry is expected: keep quiet.
        level = logging.DEBUG if yielding else logging.WARNING
    elif outcome == "crashed":
        level = logging.ERROR
    if session_s is not None and session_s >= STABLE_SESSION_S:
        delay = BACKOFF_START_S   # a real connection; a board that accepts and drops keeps backing off
    return Step(state, text, delay, min(delay * 2, BACKOFF_MAX_S), level, keep)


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
    def __init__(self, config: Config, providers: Providers, link: BoardLink | None = None) -> None:
        self.config = config
        # How to reach the board: its address and the token and certificate together, re-read
        # on every connect (`bureau run`: from the keychain and config folder, so a `bureau
        # pair` run meanwhile takes effect without a restart).
        self.link = link or BoardLink.from_config(config)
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
        self._saved_diag_at = float("-inf")
        self._saved_diag_identity: tuple[Any, Any] | None = None
        self.board_firmware: str | None = None         # its firmware version, from `welcome`
        self.updater = Updater(self.link, repo=config.updates.repo,
                               github_token=config.github.token, interval_h=config.updates.interval_h,
                               computer=clip_utf8(computer_name(), 31),
                               signing_pubkey_pem=config.updates.signing_pubkey)
        self._yielding: BoardBusy | None = None   # set while another companion has the board
        # What the tray icon shows: "connecting" | "connected" | "busy" | "error", and a short why.
        self.state = "connecting"
        self.state_detail = ""
        self.on_state: Callable[[str, str], None] | None = None   # called from the loop's thread
        self._alert_at = float("-inf")     # when the lights last changed colour for a session
        self._alerting: asyncio.Future | None = None
        self._usage_pending = False        # the 90 % red is still to show (the lights were busy)
        self._shortcut_at: dict[tuple[str, str], float] = {}   # last launch per configured control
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
            log.debug("ignoring %s", printable(redact.scrub(msg.type, [self.link.token]), 64))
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
            self._record_launch(("shortcut", aid))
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
            lid = aid.partition(":")[0]
            if any(c.id == lid and c.kind == "apple" for c in self.config.lights):
                self._record_launch(("light", lid))
            reason = await asyncio.wait_for(asyncio.to_thread(self.lights.handle, aid), ACTION_TIMEOUT_S)
            self.lights_feed.refresh()  # send the new state straight away
            if reason:
                raise ActionError(reason)

    def _record_launch(self, key: tuple[str, str]) -> None:
        now = time.monotonic()
        while self._launches and now - self._launches[0] >= SHORTCUT_BURST_S:
            self._launches.popleft()
        if (now - self._shortcut_at.get(key, float("-inf")) < SHORTCUT_GAP_S
                or len(self._launches) >= SHORTCUT_BURST):
            raise ActionError("too soon")
        self._shortcut_at[key] = now
        self._launches.append(now)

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
        now = time.monotonic()
        identity = diag.get("firmware"), diag.get("reset_reason")
        if identity == self._saved_diag_identity and now - self._saved_diag_at < 30:
            return
        self._saved_diag_at, self._saved_diag_identity = now, identity
        try:
            atomic_write_text(self.diag_path(), json.dumps(diag, indent=2) + "\n")
        except OSError as e:
            self._trouble("board diag", e)

    # ---- session ------------------------------------------------------------
    async def session(self, ws) -> None:
        self.link.check_credentials()
        hello = protocol.hello(self.link.token, __version__, self.p.os_name, self.capabilities,
                               computer=clip_utf8(computer_name(), 31), yield_=self._yielding is not None)
        await ws.send(hello.encode())

        reply = protocol.decode(await asyncio.wait_for(ws.recv(), HELLO_TIMEOUT_S))
        if busy := _board_busy(reply):
            raise busy
        if reply.type == "error":
            code = printable(redact.scrub(reply.data.get("code"), [self.link.token]), 40)
            message = printable(redact.scrub(reply.data.get("message", ""), [self.link.token]), 120)
            raise AuthError(f"{code}: {message}")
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
            tasks = [tg.create_task(runner.run(feed, welcome)) for feed in self.active_feeds()]
            if self.config.updates.firmware:
                tasks.append(tg.create_task(self._firmware_updates()))
            try:
                await recv_loop()
            finally:
                for task in tasks:
                    task.cancel()

    async def _firmware_updates(self) -> None:
        """Looks for newer firmware on GitHub now and then and offers it to the board (updates.py).
        The board's own question decides; a failure here never ends the session."""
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

    async def run(self, once: bool = False) -> None:
        """Connect, and keep reconnecting with backoff (`next_step` says how). `once` is for tests."""
        delay = BACKOFF_START_S
        while True:
            auth_failed: AuthError | None = None
            busy_now = False
            up_since: float | None = None
            step: Step | None = None

            def took(outcome: str, **kw) -> Step:
                """The policy's answer for this outcome; the first one in a round decides."""
                nonlocal step
                session_s = None if up_since is None else time.monotonic() - up_since
                answer = next_step(outcome, delay, session_s, bool(self._yielding), **kw)
                step = step or answer
                return answer

            # The token and the certificate are read together, fresh, before every connection.
            await asyncio.to_thread(self.link.refresh)
            credential_error = self.link.credential_error
            if credential_error or not self.link.token:
                state = "credentials" if credential_error else "unpaired"
                error = credential_error or AuthError("no board token")
                self.set_state(state, str(error))
                if once:
                    raise error
                await asyncio.sleep(5)
                continue
            try:
                level, show = connecting(bool(self._yielding), self.state)
                log.log(level, "connecting to %s", self.link.url)
                if show:
                    self.set_state("connecting", "")
                # The link connects straight to the board (proxy=None: `hello` carries its token),
                # and with the board's certificate saved, wss:// trusting that certificate alone.
                async with websockets.connect(self.link.url, open_timeout=CONNECT_TIMEOUT_S, max_size=65536,
                                              **self.link.connect_args()) as ws:
                    up_since = time.monotonic()
                    await self.session(ws)
                took("closed")
            except* BoardBusy as eg:
                busy = eg.exceptions[0]
                answer = took("busy", detail=busy.describe())
                if not self._yielding or self._yielding.by != busy.by:
                    log.log(answer.log_level, "%s; waiting, and trying again every %g s. Two companions on one "
                            "board keep replacing each other: stop one (`bureau autostart --status`).",
                            busy.describe(), BUSY_RETRY_S)
                self._yielding = busy
                busy_now = True
            except* AuthError as eg:
                auth_failed = eg.exceptions[0]
                changed = await asyncio.to_thread(self.link.refresh)
                answer = took("auth", credentials_changed=changed)
                if changed:
                    log.log(answer.log_level, "board rejected the old token; the keychain has a new one "
                            "(paired again?): retrying")
                else:
                    log.log(answer.log_level, "board rejected us (%s). Pair again with `bureau pair` "
                            "(or check `bureau set-token`)", auth_failed)
            except* ssl.SSLCertVerificationError as eg:
                # Not the board this computer paired with: a new identity on the board, or something
                # in between. Never falls back to plaintext.
                answer = took("certificate")
                log.log(answer.log_level, "%s (%s)", tls.CHANGED_HINT, eg.exceptions[0])
            except* (OSError, ConnectionClosed, TimeoutError, protocol.ProtocolError) as eg:
                answer = took("lost")
                if not busy_now:   # the close that follows `replaced` is already explained
                    log.log(answer.log_level, "connection lost: %s", eg.exceptions[0])
            except* Exception as eg:
                # A bug somewhere: log it and reconnect instead of exiting.
                answer = took("crashed")
                log.log(answer.log_level, "session crashed, reconnecting", exc_info=eg.exceptions[0])
            assert step is not None
            if step.state is not None:
                self.set_state(step.state, step.detail)
            if not step.keep_yielding:
                self._yielding = None
            delay = step.delay
            if once:
                if auth_failed:
                    raise auth_failed
                if busy_now and self._yielding:
                    raise self._yielding   # the board was never ours: not a success
                return
            await asyncio.sleep(step.sleep_s)


def build_companion(host: str | None = None, port: int | None = None, *, no_token_hint: str) -> Companion:
    """The companion `bureau run` and the tray both start: the config, the log filter for its
    secrets, and a Board link whose credentials are re-read on every connect. `host` and `port`
    are the command line's `--host` / `--port` (see BoardLink.active_port for what the port means)."""
    from . import config, providers, redact
    from .board import stored_credentials

    cfg = config.load()
    redact.install([*config.secrets(cfg), config.github_token(cfg)])
    link = BoardLink.from_config(cfg, host=host, port=port, source=stored_credentials)
    if not link.token:
        log.warning("%s", no_token_hint)
    return Companion(cfg, providers.load(), link)
