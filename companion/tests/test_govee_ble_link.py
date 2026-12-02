"""BleLink, the Bluetooth side of the Govee lights, against a fake BleakClient: who gets the radio
when, and that no connection is left open. No Bluetooth needed; the timings are scaled down."""

import asyncio
import sys
import threading
import time
import types

import pytest

from bureau.providers.common import govee_ble as gb

FAR, NEAR, OTHER = "AA:00:00:00:00:01", "AA:00:00:00:00:02", "AA:00:00:00:00:03"


class Radio:
    """What the fake lights do. A light in `far` takes `far_s` to fail its connect (out of range)."""

    def __init__(self) -> None:
        self.far: set[str] = set()
        self.far_s = 0.4
        self.notify_error: BaseException | None = None
        self.notify_hangs = False
        self.clients: list = []
        self.log: list[tuple[str, str]] = []
        self.connecting = threading.Event()

    def client_class(self):
        radio = self

        class FakeClient:
            def __init__(self, address: str, timeout: float = 10.0) -> None:
                self.address, self.is_connected, self.disconnected = address, False, False
                self.notify = None
                radio.clients.append(self)

            async def connect(self) -> None:
                radio.log.append(("connect", self.address))
                if self.address in radio.far:
                    radio.connecting.set()
                    await asyncio.sleep(radio.far_s)
                    raise TimeoutError("device not found")
                self.is_connected = True

            async def start_notify(self, _char, callback) -> None:
                if radio.notify_error:
                    raise radio.notify_error
                if radio.notify_hangs:
                    await asyncio.sleep(5)
                self.notify = callback

            async def write_gatt_char(self, _char, data: bytes, response: bool = False) -> None:
                radio.log.append(("write", self.address))
                # A write is acked with `33 <cmd>`, a read answered with `aa <cmd> 01`.
                self.notify(None, bytearray(gb.frame(data[0], data[1], 1 if data[0] == gb.READ else 0)))

            async def disconnect(self) -> None:
                self.is_connected, self.disconnected = False, True

        return FakeClient


@pytest.fixture
def radio(monkeypatch):
    r = Radio()
    monkeypatch.setitem(sys.modules, "bleak", types.SimpleNamespace(BleakClient=r.client_class()))
    return r


@pytest.fixture
def link():
    ln = gb.BleLink()
    ln.GAP_S, ln.ANSWER_S = 0.01, 0.1
    ln.start()
    yield ln
    ln.stop()


def in_thread(fn, *args, **kwargs):
    out: dict = {}
    t = threading.Thread(target=lambda: out.setdefault("v", fn(*args, **kwargs)), daemon=True)
    t.start()
    return t, out


def test_a_tap_expires_while_waiting_for_a_slow_status_read(radio, link):
    radio.far.add(FAR)
    poll, polled = in_thread(link.exchange, FAR, gb.QUERIES, timeout=0.5)
    assert radio.connecting.wait(1)                  # the read is searching for a light out of range
    on = gb.power_frame(True)
    started = time.monotonic()
    replies = link.exchange(NEAR, [on], timeout=0.1)
    assert replies is None
    assert time.monotonic() - started < 0.3
    poll.join(2)
    assert polled["v"] is None                       # the far light still counts as not found
    assert not any(address == NEAR for _, address in radio.log)


def test_a_tap_goes_ahead_of_a_waiting_status_read(radio, link):
    radio.far.add(FAR)
    first, _ = in_thread(link.exchange, FAR, gb.QUERIES, timeout=0.5)
    assert radio.connecting.wait(1)
    second, read = in_thread(link.exchange, OTHER, gb.QUERIES, timeout=0.8)
    time.sleep(0.1)                                  # the second read is waiting for the radio
    on = gb.power_frame(True)
    assert gb.acked(link.exchange(NEAR, [on], timeout=0.5), on)
    second.join(2)
    assert len(read["v"]) == len(gb.QUERIES)         # the read got its answers after the tap
    connects = [a for kind, a in radio.log if kind == "connect"]
    assert connects == [FAR, NEAR, OTHER]
    first.join(2)


def test_a_failed_start_notify_closes_the_connection(radio, link):
    radio.notify_error = OSError("notify refused")
    assert link.exchange(NEAR, gb.QUERIES, timeout=0.5) is None
    assert len(radio.clients) == 1 and radio.clients[0].disconnected
    assert NEAR not in link._clients


def test_notifications_keep_only_the_latest_frames_and_drop_clears_them(radio, link):
    assert link.exchange(NEAR, gb.QUERIES, timeout=0.5)
    callback = radio.clients[0].notify
    samples = [gb.frame(gb.READ, gb.CMD_BRIGHTNESS, n) for n in range(30)]
    for sample in samples:
        callback(None, sample)
    callback(None, b"x" * 21)
    assert list(link._replies[NEAR]) == samples[-link.MAX_REPLIES:]
    asyncio.run_coroutine_threadsafe(link._drop(NEAR), link._loop).result(1)
    assert NEAR not in link._replies and radio.clients[0].disconnected
    callback(None, samples[0])  # a final notification from the old connection
    assert NEAR not in link._replies


def test_a_start_notify_cut_short_by_the_timeout_closes_the_connection(radio, link):
    radio.notify_hangs = True
    assert link.exchange(NEAR, gb.QUERIES, timeout=0.1) is None
    end = time.monotonic() + 1
    while radio.clients and not radio.clients[0].disconnected and time.monotonic() < end:
        time.sleep(0.01)
    assert len(radio.clients) == 1 and radio.clients[0].disconnected
    assert NEAR not in link._clients
