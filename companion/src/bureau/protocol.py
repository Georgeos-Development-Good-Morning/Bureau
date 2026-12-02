"""Message encoding for the Bureau protocol. See PROTOCOL.md at the repo root."""

from __future__ import annotations

import json
from dataclasses import dataclass, field
from typing import Any

VERSION = 1

ID_MAX_BYTES = 23       # longest id the board keeps and can send back in `action` (PROTOCOL.md, `config`)


def board_can_send_id(s: str) -> bool:
    """Whether the board keeps this id: at most ID_MAX_BYTES bytes of UTF-8, no control characters."""
    return len(s.encode("utf-8")) <= ID_MAX_BYTES and not any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in s)


# Capabilities the board knows how to show. Providers report a subset of these.
KNOWN_CAPABILITIES = frozenset({
    "stats.cpu", "stats.ram", "stats.gpu", "stats.disk", "stats.net",
    "media", "shortcuts", "claude", "transit", "github", "lights",
    "countdowns", "uptime", "media.art", "media.lyrics",
})


class ProtocolError(ValueError):
    pass


def clip_utf8(text: str, max_bytes: int) -> str:
    """At most `max_bytes` of UTF-8, cut between characters."""
    return text.encode("utf-8")[:max_bytes].decode("utf-8", "ignore")


def printable(text: Any, max_bytes: int) -> str:
    """Text that came over the network (a board, an mDNS answer), made safe to print or log:
    printable characters only (no ESC sequences, no CR/LF to forge log lines), clipped."""
    return clip_utf8("".join(c for c in str(text) if c.isprintable()), max_bytes)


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
    except RecursionError:   # nested too deep to parse
        raise ProtocolError("not JSON: nested too deep") from None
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


def hello(token: str, version: str, os_name: str, capabilities: set[str],
          computer: str = "", yield_: bool = False) -> Message:
    """`computer` names this machine to another companion the board turns away;
    `yield_` (after being replaced) asks the board not to take over from one still talking."""
    companion = {"name": "bureau", "version": version, "os": os_name}
    if computer:
        companion["computer"] = computer
    data: dict[str, Any] = {
        "token": token,
        "companion": companion,
        "capabilities": sorted(capabilities & KNOWN_CAPABILITIES),
    }
    if yield_:
        data["yield"] = True
    return Message("hello", data)
