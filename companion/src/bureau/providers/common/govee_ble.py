"""Govee lights over Bluetooth, for the models that have no LAN Control.

Govee doesn't document its Bluetooth protocol; what is here comes from the community's
captures of the Govee app (Mezzle/govee-bluetooth, Beshelmek/govee_ble_lights, both MIT),
and was checked on an H6102 strip.

Every frame is 20 bytes: a type (0x33 write, 0xAA read), a command, up to 17 payload
bytes padded with zeros, and an XOR of the first 19 bytes. Frames are written to one
characteristic; the light answers on another (notifications): an `33 <cmd> 00…` ack for
a write, the value for a read.

Models differ in how they take a colour ("dialects"): the classic strips use sub-mode
0x02, RGBIC strips and lamps 0x15 (one colour for every segment), RGBWW lights 0x0D
(which carries a colour temperature as well). Brightness is 0-255 on some, 0-100 on others,
and 0 is never sent (it doubles as "off" on several firmwares).

The Bluetooth side (bleak) is optional: add `--extra bluetooth` to your usual `uv sync`.
"""

from __future__ import annotations

import asyncio
import logging
import math
import threading
import time
from collections import deque
from dataclasses import dataclass
from typing import Any

log = logging.getLogger(__name__)

WRITE_CHAR = "00010203-0405-0607-0809-0a0b0c0d2b11"
NOTIFY_CHAR = "00010203-0405-0607-0809-0a0b0c0d2b10"
FRAME = 20
WRITE, READ = 0x33, 0xAA
CMD_POWER, CMD_BRIGHTNESS, CMD_MODE = 0x01, 0x04, 0x05
LEGACY, RGBIC, RGBWW = 0x02, 0x15, 0x0D        # colour sub-modes ("dialects")
SCENE_MODE = 0x04
DIALECTS = {"legacy": LEGACY, "rgbic": RGBIC, "rgbww": RGBWW}

# Which models speak which dialect. Anything else is taken to be a classic strip.
RGBIC_MODELS = frozenset((
    "H6102", "H6143", "H6144", "H619A", "H619B", "H619C", "H619E", "H619Z", "H61A0", "H61A1", "H61A2",
    "H618A", "H61B5", "H61E1", "H61E5", "H6168", "H6199", "H617A", "H6052", "H6056", "H6059", "H6061",
    "H6062", "H6065", "H6072", "H6076"))
RGBWW_MODELS = frozenset(("H6181", "H6006", "H6008", "H6010"))
# 0-255 brightness on these, whatever their dialect says (H6102: checked, a byte of 200 is kept).
BRIGHTNESS_255 = frozenset(("H6102",))

# Built-in scenes started with `33 05 04 <code, little-endian>`, for the classic strips and the
# H6181 (Candlelight checked on one). Other models' scene codes differ and aren't offered.
LEGACY_SCENES: dict[str, int] = {
    "Sunrise": 0x00, "Sunset": 0x01, "Movie": 0x04, "Dating": 0x05,
    "Romantic": 0x07, "Blinking": 0x08, "Candlelight": 0x09, "Snowflake": 0x0F,
}


@dataclass(frozen=True)
class Profile:
    dialect: int          # LEGACY | RGBIC | RGBWW
    brightness_max: int   # 255 or 100

    @property
    def scenes(self) -> dict[str, int]:
        return LEGACY_SCENES if self.dialect in (LEGACY, RGBWW) else {}


def profile_for(model: str, dialect: str = "") -> Profile:
    """The wire quirks of a model ("H6102"); `dialect` ("legacy" / "rgbic" / "rgbww") overrides the table."""
    model = model.strip().upper()
    if dialect in DIALECTS:
        mode = DIALECTS[dialect]
    else:
        mode = RGBIC if model in RGBIC_MODELS else RGBWW if model in RGBWW_MODELS else LEGACY
    top = 255 if model in BRIGHTNESS_255 or (mode == LEGACY and model not in RGBWW_MODELS) else 100
    return Profile(mode, top)


def model_from_name(name: str) -> str:
    """"Govee_H6102_3456", "ihoment_H6159_1A2B", "GBK_H6181_9F1C" -> the model, else ""."""
    parts = (name or "").split("_")
    if len(parts) >= 2 and parts[0].lower() in ("govee", "ihoment", "gbk", "minger"):
        m = parts[1].upper()
        if len(m) == 5 and m[0] == "H" and m[1].isdigit() and m.isalnum():
            return m
    return ""


# ---- frames ------------------------------------------------------------------------------------
def frame(kind: int, cmd: int, *payload: int) -> bytes:
    body = bytes([kind, cmd, *payload])
    if len(body) > FRAME - 1:
        raise ValueError("Govee frame payload too long")
    body = body.ljust(FRAME - 1, b"\0")
    x = 0
    for b in body:
        x ^= b
    return body + bytes([x])


def valid(f: bytes) -> bool:
    if len(f) != FRAME:
        return False
    x = 0
    for b in f[:-1]:
        x ^= b
    return x == f[-1]


def power_frame(on: bool) -> bytes:
    return frame(WRITE, CMD_POWER, 1 if on else 0)


def brightness_frame(pct: int, p: Profile) -> bytes:
    """`pct` 1-100 -> the light's own scale, never 0."""
    pct = max(1, min(100, pct))
    level = pct if p.brightness_max == 100 else max(1, round(pct * 255 / 100))
    return frame(WRITE, CMD_BRIGHTNESS, level)


def color_frame(rgb: tuple[int, int, int], p: Profile) -> bytes:
    r, g, b = rgb
    if p.dialect == RGBIC:
        return frame(WRITE, CMD_MODE, RGBIC, 0x01, r, g, b, 0, 0, 0, 0, 0, 0xFF, 0x7F)
    if p.dialect == RGBWW:
        return frame(WRITE, CMD_MODE, RGBWW, r, g, b, 0, 0, 0, 0, 0)
    return frame(WRITE, CMD_MODE, LEGACY, r, g, b, 0x00)


def white_frame(kelvin: int, p: Profile) -> bytes:
    if p.dialect == RGBWW:
        kelvin = round(kelvin / 100) * 100   # these firmwares take 100 K steps
    tr, tg, tb = kelvin_to_rgb(kelvin)
    hi, lo = (kelvin >> 8) & 0xFF, kelvin & 0xFF
    if p.dialect == RGBIC:
        return frame(WRITE, CMD_MODE, RGBIC, 0x01, 0xFF, 0xFF, 0xFF, hi, lo, tr, tg, tb, 0xFF, 0x7F)
    if p.dialect == RGBWW:
        return frame(WRITE, CMD_MODE, RGBWW, 0xFF, 0xFF, 0xFF, hi, lo, tr, tg, tb)
    return frame(WRITE, CMD_MODE, LEGACY, 0xFF, 0xFF, 0xFF, 0x01, tr, tg, tb)


def scene_frame(code: int) -> bytes:
    return frame(WRITE, CMD_MODE, SCENE_MODE, code & 0xFF, (code >> 8) & 0xFF)


QUERIES = (frame(READ, CMD_POWER), frame(READ, CMD_BRIGHTNESS), frame(READ, CMD_MODE, 0x01))


def kelvin_to_rgb(kelvin: int) -> tuple[int, int, int]:
    """The colour of a black body at `kelvin` (Tanner Helland's fit), for the lights that mix white."""
    t = max(1000, min(40000, kelvin)) / 100

    def clip(v: float) -> int:
        return int(max(0, min(255, round(v))))

    if t <= 66:
        r, g = 255.0, 99.4708025861 * math.log(t) - 161.1195681661
        b = 0.0 if t <= 19 else 138.5177312231 * math.log(t - 10) - 305.0447927307
    else:
        r = 329.698727446 * (t - 60) ** -0.1332047592
        g = 288.1221695283 * (t - 60) ** -0.0755148492
        b = 255.0
    return clip(r), clip(g), clip(b)


def acked(replies: list[bytes], sent: bytes) -> bool:
    """Did the light answer this write with its `33 <cmd>` ack?"""
    return any(valid(r) and r[0] == WRITE and r[1] == sent[1] for r in replies)


def parse_status(replies: list[bytes], p: Profile) -> dict[str, Any]:
    """Read replies -> what they say: "on", "brightness" (1-100), "color" (r, g, b), "kelvin",
    "mode" (the sub-mode). Only what was answered; nothing for a frame that doesn't check out."""
    out: dict[str, Any] = {}
    for r in replies:
        if not valid(r) or r[0] != READ:
            continue
        cmd, pl = r[1], r[2:FRAME - 1]
        if cmd == CMD_POWER and pl[0] in (0, 1):
            out["on"] = bool(pl[0])
        elif cmd == CMD_BRIGHTNESS:
            raw = pl[0] if p.brightness_max == 255 else min(pl[0], 100)
            out["brightness"] = max(1, round(raw * 100 / p.brightness_max))
        elif cmd == CMD_MODE:
            mode = out["mode"] = pl[0]
            if mode == LEGACY:
                if pl[4] == 0x01:
                    out["white"] = True                 # a white the light doesn't name in kelvin
                else:
                    out["color"] = (pl[1], pl[2], pl[3])
            elif mode == RGBWW:
                kelvin = pl[4] << 8 | pl[5]
                if kelvin:
                    out["kelvin"] = kelvin
                else:
                    out["color"] = (pl[1], pl[2], pl[3])
            elif mode == RGBIC:
                kelvin = pl[2] << 8 | pl[3]
                if kelvin:
                    out["kelvin"] = kelvin
    return out


# ---- the radio -----------------------------------------------------------------------------------
def bluetooth_available() -> bool:
    try:
        import bleak  # noqa: F401
    except ImportError:
        return False
    return True


class BleLink:
    """Talks to Govee lights over the computer's Bluetooth: one asyncio loop in a thread of its own,
    one light at a time (the Windows stack copes badly with parallel connects). A connection is
    kept while it is in use and closed after `idle_s`, so the Govee app can reach the light too.
    A tap (any write) goes ahead of the status reads waiting for the radio."""

    CONNECT_S = 8.0
    GAP_S = 0.1       # between writes: the lights drop frames sent back to back
    ANSWER_S = 0.8    # how long to wait for the last answer
    MAX_REPLIES = 16

    def __init__(self, idle_s: float = 15.0) -> None:
        self.idle_s = idle_s
        self._loop: asyncio.AbstractEventLoop | None = None
        self._clients: dict[str, Any] = {}       # address -> BleakClient
        self._used: dict[str, float] = {}
        self._replies: dict[str, deque[bytes]] = {}
        self._lock: asyncio.Lock | None = None
        self._taps = 0                           # taps waiting for the lock
        self._started = threading.Event()

    def start(self) -> None:
        if self._loop:
            return
        threading.Thread(target=self._run, daemon=True, name="govee-ble").start()
        self._started.wait(5)

    def _run(self) -> None:
        loop = asyncio.new_event_loop()
        asyncio.set_event_loop(loop)
        self._loop = loop
        self._lock = asyncio.Lock()
        loop.create_task(self._close_idle())
        self._started.set()
        loop.run_forever()

    def stop(self) -> None:
        loop = self._loop
        if not loop:
            return
        fut = asyncio.run_coroutine_threadsafe(self._close_all(), loop)
        try:
            fut.result(5)
        except Exception:
            pass
        loop.call_soon_threadsafe(loop.stop)
        self._loop = None

    def exchange(self, address: str, frames: list[bytes] | tuple[bytes, ...], timeout: float = 9.5) -> list[bytes] | None:
        """Blocking. Writes the frames and returns every answer the light sent, or None when it
        couldn't be reached. The timeout covers queueing, connection, writes and answers."""
        deadline = time.monotonic() + timeout
        loop = self._loop
        if not loop:
            return None
        fut = asyncio.run_coroutine_threadsafe(self._exchange(address, list(frames), deadline), loop)
        try:
            return fut.result(max(0, deadline - time.monotonic()))
        except Exception as e:   # timeout, Bluetooth off, out of range
            fut.cancel()
            log.debug("Bluetooth light %s: %s", address, e)
            return None

    async def _exchange(self, address: str, frames: list[bytes], deadline: float) -> list[bytes] | None:
        assert self._lock
        tap = any(f[0] == WRITE for f in frames)
        acquired = False
        try:
            async with asyncio.timeout(max(0, deadline - time.monotonic())):
                self._taps += tap
                try:
                    while time.monotonic() < deadline:
                        await self._lock.acquire()
                        if tap or not self._taps:
                            acquired = True
                            break
                        # A waiting tap gets the next turn.
                        self._lock.release()
                finally:
                    self._taps -= tap
                if not acquired or time.monotonic() >= deadline:
                    return None
                return await self._talk(address, frames, deadline)
        except asyncio.CancelledError:
            if acquired:
                await self._drop(address)
            raise
        except Exception as e:   # timeout, Bluetooth off, out of range
            log.debug("Bluetooth light %s: %s (%s)", address, e, type(e).__name__)
            if acquired:
                await self._drop(address)
            return None
        finally:
            if acquired:
                self._lock.release()

    async def _talk(self, address: str, frames: list[bytes], deadline: float) -> list[bytes]:
        client = await self._client(address)
        replies = self._replies[address]
        replies.clear()
        for f in frames:
            if time.monotonic() >= deadline:
                raise TimeoutError("Bluetooth exchange deadline exceeded")
            await client.write_gatt_char(WRITE_CHAR, f, response=False)
            await asyncio.sleep(self.GAP_S)
        # Only answers to what was sent count: the lights also push frames of their own.
        wanted = {(WRITE if f[0] == WRITE else READ, f[1]) for f in frames}
        matching = lambda: [r for r in replies if valid(r) and (r[0], r[1]) in wanted]
        end = min(deadline, time.monotonic() + self.ANSWER_S)
        while len(matching()) < len(frames) and time.monotonic() < end:
            await asyncio.sleep(0.05)
        self._used[address] = time.monotonic()
        return matching()

    async def _client(self, address: str) -> Any:
        client = self._clients.get(address)
        if client and client.is_connected:
            return client
        await self._drop(address)
        from bleak import BleakClient

        client = BleakClient(address, timeout=self.CONNECT_S)
        replies: deque[bytes] = deque(maxlen=self.MAX_REPLIES)

        def notified(_char: Any, data: bytearray) -> None:
            if len(data) == FRAME:
                replies.append(bytes(data))

        try:
            await client.connect()
            await client.start_notify(NOTIFY_CHAR, notified)
        except BaseException:   # failed or cancelled: nothing else would ever close this link
            await _disconnect(client)
            raise
        self._clients[address] = client
        self._replies[address] = replies
        return client

    async def _drop(self, address: str) -> None:
        client = self._clients.pop(address, None)
        self._replies.pop(address, None)
        self._used.pop(address, None)
        if client:
            await _disconnect(client)

    async def _close_idle(self) -> None:
        while True:
            await asyncio.sleep(2)
            now = time.monotonic()
            assert self._lock
            async with self._lock:
                for address in [a for a in self._clients if now - self._used.get(a, 0) > self.idle_s]:
                    await self._drop(address)

    async def _close_all(self) -> None:
        for address in list(self._clients):
            await self._drop(address)
        for task in asyncio.all_tasks():
            if task is not asyncio.current_task():
                task.cancel()


async def _disconnect(client: Any) -> None:
    try:
        await client.disconnect()
    except Exception:
        pass


def printable(text: str, limit: int = 32) -> str:
    """A device-supplied string made safe to print: printable characters only, at most `limit`."""
    return "".join(ch for ch in text if ch.isprintable())[:limit]


async def discover(timeout: float = 10.0) -> list[dict[str, Any]]:
    """Govee lights advertising nearby: [{"address", "name", "model", "rssi"}], strongest first."""
    from bleak import BleakScanner

    found = await BleakScanner.discover(timeout=timeout, return_adv=True)
    out = []
    for address, (device, adv) in found.items():
        name = printable(adv.local_name or device.name or "")
        if model := model_from_name(name):
            out.append({"address": address.upper(), "name": name, "model": model, "rssi": adv.rssi})
    return sorted(out, key=lambda d: -d["rssi"])
