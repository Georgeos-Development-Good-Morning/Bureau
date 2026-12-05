"""The mock board keeps the firmware's transport rules (PROTOCOL.md, "Transport" and "Binary
frames"; hub_session.c, hub_proto.c), so the end-to-end tests catch what a real board would refuse."""

import asyncio

import pytest
import websockets

from bureau import protocol
from bureau.protocol import Message
from bureau.tools.mock_board import CHECKS, PREAUTH_MAX, TEXT_MAX, MockBoard


async def _signed_in(board):
    server = await websockets.serve(board.handler, "127.0.0.1", 0)
    port = server.sockets[0].getsockname()[1]
    ws = await websockets.connect(f"ws://127.0.0.1:{port}", max_size=None)
    await ws.send(Message("hello", {"token": "t", "companion": {"name": "test"}}).encode())
    assert protocol.decode(await ws.recv()).type == "welcome"
    return server, ws


async def _until(predicate, timeout=2.0):
    for _ in range(int(timeout / 0.02)):
        if predicate():
            return
        await asyncio.sleep(0.02)
    raise AssertionError("timed out")


async def test_bad_json_after_hello_is_ignored_not_the_end():
    board = MockBoard("t", quiet=True)
    server, ws = await _signed_in(board)
    await ws.send("{not json")
    await ws.send(Message("lyrics", {"line": ""}).encode())
    await _until(lambda: board.received)
    assert board.received[0].type == "lyrics"
    assert any("not a valid JSON message" in p for p in board.problems)
    await ws.close()
    server.close()


async def test_text_frame_over_16_kib_drops_the_connection():
    board = MockBoard("t", quiet=True)
    server, ws = await _signed_in(board)
    big = Message("lyrics", {"line": "x" * TEXT_MAX}).encode()
    await ws.send(big)
    with pytest.raises(websockets.ConnectionClosed):
        await asyncio.wait_for(ws.recv(), 2)
    assert not board.received and any("text frame" in p for p in board.problems)
    server.close()


async def test_frame_before_hello_over_2048_bytes_drops_the_connection():
    board = MockBoard("t", quiet=True)
    server = await websockets.serve(board.handler, "127.0.0.1", 0)
    port = server.sockets[0].getsockname()[1]
    async with websockets.connect(f"ws://127.0.0.1:{port}") as ws:
        await ws.send(Message("hello", {"token": "t", "pad": "x" * PREAUTH_MAX}).encode())
        with pytest.raises(websockets.ConnectionClosed):
            await asyncio.wait_for(ws.recv(), 2)
    assert board.hello is None and any("before hello" in p for p in board.problems)
    server.close()


async def test_binary_frame_of_unknown_kind_or_format_is_flagged():
    board = MockBoard("t", quiet=True)
    server, ws = await _signed_in(board)
    await ws.send(b"BA\x01\x01\x00\x00\x00\x00")     # "no cover": fine
    await ws.send(b"BA\x02\x01\x00\x00\x00\x00")     # kind 2: the board ignores it
    await ws.send(b"BA\x01\x02\x00\x00\x00\x00")     # format 2: likewise
    await _until(lambda: len(board.binary) == 3)
    assert [p for p in board.problems if "kind" in p] == [
        "binary frame of kind 2, format 1: the board ignores it",
        "binary frame of kind 1, format 2: the board ignores it"]
    await ws.close()
    server.close()


def test_brightness_zero_is_accepted_like_the_firmware():
    light = {"id": "desk", "kind": "light", "on": True, "can_on_off": True}
    assert CHECKS["lights"]({"lights": [{**light, "brightness": 0}]}) == []
    assert CHECKS["lights"]({"lights": [{**light, "brightness": 101}]})
    assert CHECKS["lights"]({"lights": [{**light, "brightness": -1}]})


def test_lights_group_and_all_are_checked():
    check = CHECKS["lights"]
    group = {"id": "living", "kind": "light", "on": True, "can_on_off": True,
             "group": {"count": 2, "on": 1, "missing": 0}}
    entry = {"id": "living", "name": "Living room", "hidden": False, "group": True}
    assert check({"lights": [group]}) == []
    assert check({"lights": [group], "all": [entry]}) == []
    assert check({"lights": [], "all": []}) == []
    for bad in ({"count": 0, "on": 0, "missing": 0}, {"count": 9, "on": 0, "missing": 0},
                {"count": 2, "on": 3, "missing": 0}, {"count": 2, "on": 0, "missing": -1},
                {"count": 2, "on": 0}, {"count": "2", "on": 0, "missing": 0},
                {"count": True, "on": 0, "missing": 0}, [2, 1, 0]):
        assert check({"lights": [{**group, "group": bad}]}), bad
    assert check({"lights": [{**group, "scenes": []}]})
    assert check({"lights": [{**group, "via": "bluetooth"}]})
    assert check({"lights": [], "all": {}})
    assert check({"lights": [], "all": [entry] * 17})
    assert check({"lights": [], "all": [{**entry, "id": f"g{n}"} for n in range(16)]}) == []
    for bad in ({**entry, "id": "x" * 24}, {**entry, "id": "a	b"}, {**entry, "id": ""}, {**entry, "name": 3},
                {**entry, "hidden": 0}, {**entry, "group": "yes"}, {"id": "a", "name": "A", "hidden": False}, "a"):
        assert check({"lights": [], "all": [bad]}), bad


def test_lights_group_invariants_and_cross_checks():
    check = CHECKS["lights"]
    g = {"id": "g", "kind": "light", "on": True, "can_on_off": True, "group": {"count": 2, "on": 1, "missing": 0}}
    def with_group(**kw):
        group = kw.pop("group", g["group"])
        return {"lights": [{**g, **kw, "group": group}]}
    assert check(with_group(group={"count": 8, "on": 8, "missing": 0})) == []
    assert check(with_group(on=None, link="unreachable", group={"count": 2, "on": 0, "missing": 2})) == []
    assert check(with_group(group={"count": 3, "on": 2, "missing": 2}))              # on + missing > count
    assert check(with_group(group={"count": 2, "on": 0, "missing": 2}))              # all missing but on: true
    assert check(with_group(on=None, group={"count": 2, "on": 0, "missing": 2}))     # null without link
    assert check(with_group(group={"count": 2, "on": 0, "missing": 0}))              # on: true, none on
    assert check(with_group(on=False))                                               # off, one on
    assert check(with_group(on=False, group={"count": 2, "on": 0, "missing": 0})) == []
    assert check(with_group(kind="scene"))
    assert check(with_group(kind="x"))
    assert check({"lights": [{"id": "s", "kind": "scene", "group": {"count": 1, "on": 0, "missing": 0}}]})
    entry = {"id": "g", "name": "G", "hidden": False, "group": True}
    assert check({**with_group(), "all": [entry]}) == []
    assert check({**with_group(), "all": [entry, entry]})                            # duplicate id
    assert check({**with_group(), "all": []})                                        # shown but not listed
    assert check({**with_group(), "all": [{**entry, "hidden": True}]})               # shown but hidden
    assert check({**with_group(), "all": [{**entry, "group": False}]})               # group mark disagrees
