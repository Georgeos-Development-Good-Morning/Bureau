import pytest

from bureau import protocol
from bureau.protocol import Message, ProtocolError


def test_roundtrip():
    m = Message("stats", {"cpu": {"load": 12.5}})
    assert protocol.decode(m.encode()) == m


@pytest.mark.parametrize("raw", ["nope", "[]", '{"v":1}', '{"type":"x","data":[]}', '{"type":"x","v":"1"}'])
def test_rejects_bad_messages(raw):
    with pytest.raises(ProtocolError):
        protocol.decode(raw)


def test_hello_filters_unknown_capabilities():
    h = protocol.hello("t", "0.1.0", "windows", {"stats.cpu", "made.up"})
    assert h.data["capabilities"] == ["stats.cpu"]
    assert h.data["companion"]["os"] == "windows"


def test_hello_computer_and_yield_are_optional():
    h = protocol.hello("t", "0.1.0", "windows", set())
    assert "computer" not in h.data["companion"] and "yield" not in h.data   # as older companions
    h = protocol.hello("t", "0.1.0", "windows", set(), computer="DESKTOP-1", yield_=True)
    assert h.data["companion"]["computer"] == "DESKTOP-1" and h.data["yield"] is True


def test_board_busy_messages():
    from bureau.app import _board_busy
    b = _board_busy(Message("error", {"code": "replaced", "by": "LAPTOP\x1b[2J-2"}))
    assert b and b.code == "replaced" and b.by == "LAPTOP2J-2"          # no terminal escapes in logs
    assert b.describe() == "another companion (on LAPTOP2J-2) took over the board"
    b = _board_busy(Message("error", {"code": "busy"}))
    assert b and b.describe() == "another companion is using the board"
    assert _board_busy(Message("error", {"code": "busy", "by": 7})).by == ""
    assert _board_busy(Message("error", {"code": "bad_token"})) is None
    assert _board_busy(Message("welcome", {"code": "busy"})) is None


def test_too_deep_nesting_is_a_ProtocolError():
    with pytest.raises(ProtocolError):
        protocol.decode("[" * 100000 + "]" * 100000)
