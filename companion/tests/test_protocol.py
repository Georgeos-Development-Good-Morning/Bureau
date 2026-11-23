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
