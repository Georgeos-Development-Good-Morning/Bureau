"""The companion's main loop. No OS-specific code in here."""

from __future__ import annotations

import asyncio
import collections
import functools
import json
import logging
import os
import re
import time
from pathlib import Path
from typing import Any, Callable

import websockets
from websockets.exceptions import ConnectionClosed

from . import __version__, art, protocol
from .config import Config
from .pairing import computer_name
from .protocol import Message, clip_utf8, printable
from .providers import Providers
from .providers.base import ActionError, StatsProvider
from .providers.common import omp_usage
from .providers.common.claude import ClaudeTracker
from .providers.common.countdowns import Countdowns
from .providers.common.github import Github
from .providers.common import lights as lights_mod
from .providers.common.govee_cloud import GoveeCloud
from .providers.common.lights import Lights
from .providers.common.stats import NULL_SECTIONS
from .providers.common.transit_stm import StmTransit
from .providers.common.uptime import Uptime

log = logging.getLogger(__name__)

MEDIA_COMMANDS = frozenset({"play_pause", "next", "prev"})
# "seek:<seconds>" and "volume:<0-100>": ASCII digits only (str.isdigit() accepts "²").
MEDIA_VALUE = re.compile(r"^(seek|volume):([0-9]{1,6})$", re.ASCII)
ERROR_MAX_BYTES = 40     # `action_result.error`
RESULT_ID_MAX = 64       # longer ids get no result (the board never sends them)
SHORTCUT_GAP_S = 1.0     # one launch per shortcut per second, whoever asks (a real tap never needs more)
SHORTCUT_BURST = 5       # and at most this many launches, all shortcuts together...
SHORTCUT_BURST_S = 10.0  # ...in this many seconds (something cycling through every id is no person)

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
STATS_STALE_S = 10.0                # a source silent this long is sent as unknown (null), not as its last numbers
ART_RETRIES = 2                     # more tries for a cover that failed to load...
ART_RETRY_S = 10.0                  # ...at least this far apart
STABLE_SESSION_S = 30.0             # a session this long counts as a good connection (backoff resets)
MEDIA_TIMEOUT_S = 6.0
ART_TIMEOUT_S = 12.0
ACTION_TIMEOUT_S = 10.0
PROVIDER_TIMEOUT_S = 90.0           # network integrations (each request has its own 10-20 s limit)
MAX_BACKOFF_S = 15 * 60.0
ALERT_GAP_S = 20.0                  # lights turn red at most this often, however many sessions ask


class AuthError(RuntimeError):
    pass


WEAK_RSSI_DBM = -67     # below this, send small album art...
STRONG_RSSI_DBM = -62   # ...until the board's signal is back above this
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
        self._last_media: dict[str, Any] | None = None
        self.transit = StmTransit(config.transit)
        self.github = Github(config.github)
        runner = providers.shortcuts
        self.lights = Lights(config.lights,
                             runner.run_apple_shortcut if runner.has_apple_shortcuts else None,
                             cloud=GoveeCloud(config.govee_api_key) if config.govee_api_key else None)
        self._last_lights: dict[str, Any] | None = None
        self.countdowns = Countdowns(config.countdowns)
        self.uptime = Uptime(config.sites)
        omp = omp_usage.find_omp() if config.claude.omp_usage else None
        self.claude = ClaudeTracker(config.claude,
                                    usage_source=functools.partial(omp_usage.read_usage, omp) if omp else None)
        self._art_for: tuple | None = None   # the track whose cover the board has
        self._accent: str | None = None      # that cover's accent colour
        self._art_size = art.ART_SIZE        # what is sent now (smaller while the board's Wi-Fi is weak)
        self._art_size_board = art.ART_SIZE  # what this board takes (its `welcome` art_max)
        self._media_now: dict[str, Any] = {}  # the player's last state, for checking seek / volume
        self.last_diag: dict[str, Any] | None = None   # the board's last `diag`
        self._failing: dict[str, str] = {}   # what last went wrong per part, to log changes only
        self._yielding: BoardBusy | None = None   # set while another companion has the board
        # Kept across reconnects, so a read still stuck from the last session isn't doubled.
        self._stat_pollers: list[tuple[StatsProvider, Poller]] | None = None
        self._stat_last: dict[int, dict[str, Any]] = {}
        self._stat_ok: dict[int, float] = {}   # when each source last gave a fresh value
        self._art_tries = 0                  # failed cover loads for the current track
        self._art_retry_at = 0.0
        self._alert_at = float("-inf")     # when the lights last changed colour for a session
        self._alerting: asyncio.Future | None = None
        self._usage_pending = False        # the 90 % red is still to show (the lights were busy)
        self._shortcut_at: dict[str, float] = {}   # when each shortcut was last launched
        self._launches: collections.deque[float] = collections.deque()   # every launch in the last window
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
        retry = False
        if track == self._art_for:
            # The cover failed to load: a few more tries for this track, spaced out.
            if not (0 < self._art_tries <= ART_RETRIES and time.monotonic() >= self._art_retry_at):
                return None
            retry = True
        else:
            self._art_tries = 0
        self._art_for = track
        if not retry:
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
                encoded, self._accent = await asyncio.wait_for(
                    asyncio.to_thread(art.process, image, self._art_size), ART_TIMEOUT_S)
            except Exception as e:
                log.debug("cover decode failed: %s", e)
        if encoded:
            self._art_tries = 0
            return encoded
        if payload.get("title") and self._art_tries <= ART_RETRIES:
            self._art_tries += 1
            self._art_retry_at = time.monotonic() + ART_RETRY_S
        # The board already shows the blank cover on a retry: do not resend it.
        return None if retry else art.clear_frame()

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
        last good numbers for STATS_STALE_S, then unknown (null); the others are unaffected.
        """
        if self._stat_pollers is None:
            self._stat_pollers = [(sp, Poller(f"stats ({type(sp).__name__})", sp.read, STATS_READ_TIMEOUT_S))
                                  for sp in self.p.stats if sp.capabilities]

        async def one(i: int, poller: Poller) -> dict[str, Any]:
            try:
                self._stat_last[i] = await poller.poll()
                self._stat_ok[i] = time.monotonic()
                self._trouble(poller.name, None)
            except Exception as e:
                self._trouble(poller.name, e)
            last = self._stat_last.get(i, {})
            if last and time.monotonic() - self._stat_ok.get(i, 0.0) > STATS_STALE_S:
                return _null_like(last)
            return last

        data: dict[str, Any] = {}
        for part in await asyncio.gather(*(one(i, p) for i, (_, p) in enumerate(self._stat_pollers))):
            data.update(part)
        return data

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
        if kind not in ("media", "shortcut", "light"):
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
            self._last_media = None  # force a fresh media message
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
        elif kind == "light":
            done = await asyncio.wait_for(asyncio.to_thread(self.lights.handle, aid), ACTION_TIMEOUT_S)
            self._last_lights = None  # send the new state straight away
            if done is False:
                if self.lights.not_found(aid):
                    raise ActionError("not found")
                known = any(c.id == aid.partition(":")[0] for c in self.lights.lights)
                raise ActionError("failed" if known else "unknown id")

    async def _media_action(self, aid: str) -> None:
        if aid in MEDIA_COMMANDS:
            await asyncio.wait_for(self.p.media.control(aid), ACTION_TIMEOUT_S)
            return
        m = MEDIA_VALUE.match(aid)
        if not m:
            log.warning("unknown media command %s", _short(aid))
            raise ActionError("unknown id")
        verb, value = m.group(1), int(m.group(2))
        now = self._media_now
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

    def _adapt_art_to_signal(self, rssi: Any) -> None:
        """Smaller covers while the board's Wi-Fi is weak: 248 KB frames over a poor link
        stalled the board's web server long enough to drop the connection (seen at -72 dBm)."""
        if not isinstance(rssi, int) or isinstance(rssi, bool):
            return
        if rssi < WEAK_RSSI_DBM and self._art_size > art.ART_SIZE:
            log.info("board Wi-Fi is weak (%d dBm): sending smaller album art", rssi)
            self._art_size = art.ART_SIZE
        elif rssi >= STRONG_RSSI_DBM and self._art_size < self._art_size_board:
            log.info("board Wi-Fi is good again (%d dBm): full-size album art", rssi)
            self._art_size = self._art_size_board

    def on_diag(self, data: dict[str, Any]) -> None:
        """Keeps the board's last `diag` and writes it where `bureau board-info` reads it."""
        diag = clean_diag(data)
        if not diag:
            return
        diag["received_at"] = int(time.time())
        self.last_diag = diag
        log.debug("board diag %s", json.dumps(diag, separators=(",", ":")))
        self._adapt_art_to_signal(diag.get("rssi"))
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

        # A new connection: the board (maybe just restarted) has nothing yet.
        self._last_media = None
        self._last_lights = None
        self._art_for = None
        self._accent = None
        # Covers at the Music page's size if the board says it takes them, else the old size.
        self._art_size_board = art.size_for(reply.data.get("art_max"))
        weak = isinstance((self.last_diag or {}).get("rssi"), int) and self.last_diag["rssi"] < WEAK_RSSI_DBM
        self._art_size = art.ART_SIZE if weak else self._art_size_board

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
                    self._media_now = dict(payload)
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
                self._light_alert(self.claude.take_alerts(), self.claude.take_usage_alert())
                await asyncio.sleep(CLAUDE_PERIOD_S)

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
                async with websockets.connect(self.config.url, open_timeout=5) as ws:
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
            except* AuthError as eg:
                auth_failed = eg.exceptions[0]
                self._yielding = None   # a different problem now: stop deferring to another companion
                if self._reload_token():
                    log.info("board rejected the old token; the keychain has a new one (paired again?): retrying")
                    delay = 1.0
                else:
                    log.error("board rejected us (%s). Pair again with `bureau pair` (or check `bureau set-token`)",
                              auth_failed)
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
