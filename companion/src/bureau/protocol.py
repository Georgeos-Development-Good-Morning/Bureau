"""Message encoding for the Bureau protocol. See PROTOCOL.md at the repo root."""

from __future__ import annotations

import json
from dataclasses import dataclass, field
from typing import Any

VERSION = 1

# Capabilities the board knows how to show. Providers report a subset of these.
KNOWN_CAPABILITIES = frozenset({
    "stats.cpu", "stats.ram", "stats.gpu", "stats.disk", "stats.net",
    "media", "shortcuts", "claude", "transit", "github", "lights",
    "countdowns", "uptime", "media.art",
})


class ProtocolError(ValueError):
    pass


@dataclass(frozen=True)
class Message:
    type: str
    data: dict[str, Any] = field(default_factory=dict)
    v: int = VERSION

    def encode(self) -> str:
        return json.dumps({"v": self.v, "type": self.type, "data": self.data},
                          separators=(",", ":"))


def decode(raw: str | bytes) -> Message:
    try:
        obj = json.loads(raw)
    except (json.JSONDecodeError, UnicodeDecodeError) as e:
        raise ProtocolError(f"not JSON: {e}") from e
    if not isinstance(obj, dict):
        raise ProtocolError("message must be a JSON object")
    t = obj.get("type")
    if not isinstance(t, str) or not t:
        raise ProtocolError("missing 'type'")
    v = obj.get("v", VERSION)
    if not isinstance(v, int):
        raise ProtocolError("'v' must be an int")
    data = obj.get("data")
    if data is None:
        data = {}
    if not isinstance(data, dict):
        raise ProtocolError("'data' must be an object")
    return Message(type=t, data=data, v=v)


def hello(token: str, version: str, os_name: str, capabilities: set[str]) -> Message:
    return Message("hello", {
        "token": token,
        "companion": {"name": "bureau", "version": version, "os": os_name},
        "capabilities": sorted(capabilities & KNOWN_CAPABILITIES),
    })
