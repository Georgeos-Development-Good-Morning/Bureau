"""`bureau pair`: pair this computer with a board instead of typing a shared token.

1. The board shows a 6-digit code (Settings > Computer > Pair a computer, or by
   itself while nothing can sign in to it).
2. This finds the board on the network (mDNS `_bureau._tcp`, else the
   configured host), asks for the code, and sends `pair` over the WebSocket.
3. The board answers `paired` with a fresh random token, which goes into the
   OS keychain exactly like `bureau set-token` would put it there.

See PROTOCOL.md ("Pairing"). Standard library only, apart from websockets.
"""

from __future__ import annotations

import asyncio
import json
import os
import platform
import random
import re
import select
import socket
import struct
import time
from dataclasses import dataclass

from .protocol import printable

CODE = re.compile(r"^\d{6}$")
TOKEN = re.compile(r"^[0-9a-f]{64}$")
SERVICE = "_bureau._tcp.local"
MDNS_GROUP = ("224.0.0.251", 5353)
PAIR_TIMEOUT_S = 10.0
MAX_NAME = 255            # bytes in a DNS name (RFC 1035)
MAX_RECORDS = 64          # records read from one mDNS answer...
MAX_ALL_RECORDS = 512     # ...and from every answer to one query

# Errors the board can answer `pair` with, and what to tell the user.
ERRORS = {
    "bad_code": "that code is wrong. Check the code on the board's screen and run `bureau pair` again.",
    "pair_closed": "the board isn't showing a pairing code (or it expired). On the board open "
                   "Settings > Computer > Pair a computer, then run `bureau pair` again.",
    "pair_locked": "too many wrong codes: the board stopped pairing for a minute. Wait, open "
                   "Pair a computer again for a new code, and retry.",
    "bad_version": "the board speaks another protocol version; update the board or the companion.",
    "hello_required": "the board's firmware is too old to pair; set a token with `bureau set-token` instead.",
}


class PairError(RuntimeError):
    def __init__(self, code: str, message: str = "") -> None:
        super().__init__(message or ERRORS.get(code, code))
        self.code = code


@dataclass(frozen=True)
class Board:
    name: str      # mDNS instance name, e.g. "Bureau"
    host: str      # e.g. "bureau.local"
    port: int
    address: str   # IPv4 address, "" when unknown


# ---- a tiny mDNS browser (RFC 6762 one-shot query) ------------------------------------------
def _encode_name(name: str) -> bytes:
    out = b""
    for label in name.rstrip(".").split("."):
        raw = label.encode("utf-8")
        if not 0 < len(raw) < 64:
            raise ValueError(f"bad DNS label in {name!r}")
        out += bytes([len(raw)]) + raw
    return out + b"\0"


def build_query(name: str = SERVICE, qtype: int = 12, txid: int = 0) -> bytes:
    """A DNS query for `name` (PTR by default), asking for a unicast answer (QU bit)."""
    header = struct.pack("!HHHHHH", txid, 0, 1, 0, 0, 0)
    return header + _encode_name(name) + struct.pack("!HH", qtype, 0x8001)


def _read_name(buf: bytes, pos: int) -> tuple[str, int]:
    """Reads a possibly compressed name. Returns (name, position after it)."""
    labels: list[str] = []
    end = None
    jumps = 0
    size = 0
    while True:
        if pos >= len(buf):
            raise ValueError("name runs past the packet")
        n = buf[pos]
        if n & 0xC0 == 0xC0:
            if pos + 1 >= len(buf):
                raise ValueError("truncated pointer")
            if end is None:
                end = pos + 2
            pos = ((n & 0x3F) << 8) | buf[pos + 1]
            jumps += 1
            if jumps > 20:
                raise ValueError("pointer loop")
            continue
        if n & 0xC0:
            raise ValueError("bad label type")
        pos += 1
        if n == 0:
            break
        size += n + 1
        if size > MAX_NAME:   # pointers could otherwise build a name of kilobytes for every record
            raise ValueError("name too long")
        if pos + n > len(buf):
            raise ValueError("label runs past the packet")
        labels.append(buf[pos:pos + n].decode("utf-8", "replace"))
        pos += n
    return ".".join(labels), (end if end is not None else pos)


def parse_records(packet: bytes) -> list[tuple[str, int, object]]:
    """(name, type, value) for every answer/additional record we understand:
    PTR -> target name, SRV -> (port, target), A -> dotted address. Malformed packets give []."""
    try:
        if len(packet) < 12:
            return []
        _, flags, qd, an, ns, ar = struct.unpack("!HHHHHH", packet[:12])
        if not flags & 0x8000:     # a query, not a response
            return []
        pos = 12
        for _ in range(qd):
            _, pos = _read_name(packet, pos)
            pos += 4
        out: list[tuple[str, int, object]] = []
        for _ in range(min(an + ns + ar, MAX_RECORDS)):
            name, pos = _read_name(packet, pos)
            if pos + 10 > len(packet):
                break
            rtype, _, _, rdlen = struct.unpack("!HHIH", packet[pos:pos + 10])
            pos += 10
            rdata_at = pos
            pos += rdlen
            if pos > len(packet):
                break
            if rtype == 12:
                out.append((name.lower(), 12, _read_name(packet, rdata_at)[0]))
            elif rtype == 33 and rdlen >= 7:
                port = struct.unpack("!H", packet[rdata_at + 4:rdata_at + 6])[0]
                out.append((name.lower(), 33, (port, _read_name(packet, rdata_at + 6)[0])))
            elif rtype == 1 and rdlen == 4:
                out.append((name.lower(), 1, socket.inet_ntoa(packet[rdata_at:rdata_at + 4])))
        return out
    except (ValueError, struct.error, IndexError):
        return []


def boards_from(records: list[tuple[str, int, object]]) -> list[Board]:
    ptr = [v for n, t, v in records if t == 12 and n == SERVICE.lower()]
    srv = {n: v for n, t, v in records if t == 33}
    addr = {n.lower(): v for n, t, v in records if t == 1}
    found: dict[str, Board] = {}
    for inst in ptr:
        assert isinstance(inst, str)
        port, target = srv.get(inst.lower(), (80, ""))
        host = str(target).rstrip(".") or inst.split(".")[0].lower() + ".local"
        name = inst[: -len(SERVICE) - 1] if inst.lower().endswith("." + SERVICE.lower()) else inst
        # Names from any host on the LAN: printable only before they are shown.
        found[host] = Board(name=printable(name, 63), host=printable(host, 255), port=int(port),
                            address=printable(addr.get(host.lower(), ""), 15))
    return list(found.values())


def discover(timeout: float = 2.0) -> list[Board]:
    """Boards answering on this network. Empty when none (or mDNS is blocked)."""
    records: list[tuple[str, int, object]] = []
    try:
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP)
    except OSError:
        return []
    with s:
        try:
            s.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 255)
            s.bind(("", 0))   # not 5353: responders then answer us directly ("one-shot" query)
            s.sendto(build_query(txid=random.randrange(1, 0xFFFF)), MDNS_GROUP)
        except OSError:
            return []
        deadline = time.monotonic() + timeout
        while (left := deadline - time.monotonic()) > 0:
            ready, _, _ = select.select([s], [], [], left)
            if not ready:
                break
            try:
                packet, _ = s.recvfrom(9000)
            except OSError:
                break
            records += parse_records(packet)
            if len(records) >= MAX_ALL_RECORDS:   # someone on the LAN flooding answers
                break
    return boards_from(records)


# ---- the exchange -------------------------------------------------------------------------------
def pair_message(code: str, name: str, version: str, os_name: str) -> str:
    return json.dumps({"v": 1, "type": "pair", "data": {
        "code": code, "companion": {"name": name, "version": version, "os": os_name}}},
        separators=(",", ":"))


async def request_token(host: str, port: int, code: str, name: str, version: str, os_name: str,
                        timeout: float = PAIR_TIMEOUT_S) -> str:
    """Sends `pair` and returns the token from `paired`. Raises PairError or OSError."""
    import websockets

    from . import protocol

    if not CODE.match(code):
        raise PairError("bad_code", "the code is six digits")
    url = f"ws://{host}:{port}/ws"
    # proxy=None: straight to the board, never through the system's proxy (the token comes back in clear).
    async with websockets.connect(url, open_timeout=timeout, proxy=None) as ws:
        await ws.send(pair_message(code, name, version, os_name))
        try:
            raw = await asyncio.wait_for(ws.recv(), timeout)
        except websockets.ConnectionClosed:
            # The board hangs up without a word right after a wrong guess (rate limit).
            raise PairError("busy", "the board hung up: wait a second and try again") from None
    reply = protocol.decode(raw)
    if reply.type == "error":
        raise PairError(printable(reply.data.get("code", "error"), 40), printable(reply.data.get("message", ""), 120))
    token = reply.data.get("token")
    if reply.type != "paired" or not isinstance(token, str) or not TOKEN.match(token):
        raise PairError("bad_reply", f"unexpected answer from the board ({printable(reply.type, 32)})")
    return token


def computer_name() -> str:
    name = (platform.node() or os.environ.get("COMPUTERNAME") or "computer").split(".")[0]
    return name[:31] or "computer"


def run(host: str | None, port: int | None, cfg_host: str, cfg_port: int, name: str | None,
        ask=input, save=None, find=discover, out=print) -> int:
    """The `bureau pair` command. Returns the exit code. `ask`, `save`, `find` and `out`
    are replaceable for tests."""
    from . import __version__, config
    from .providers import load as load_providers

    if save is None:
        save = config.set_token
    target_host, target_port = host, port
    found_host = ""
    if not target_host:
        out("looking for boards on this network...")
        boards = find()
        if len(boards) == 1:
            b = boards[0]
            target_host, target_port, found_host = b.address or b.host, port or b.port, b.host
            out(f"found {b.name} at {b.host}" + (f" ({b.address})" if b.address else ""))
        elif len(boards) > 1:
            for i, b in enumerate(boards, 1):
                out(f"  {i}. {b.name} at {b.host}" + (f" ({b.address})" if b.address else ""))
            pick = ask("which one? [1] ").strip() or "1"
            if not pick.isdigit() or not 1 <= int(pick) <= len(boards):
                out("no such board")
                return 2
            b = boards[int(pick) - 1]
            target_host, target_port, found_host = b.address or b.host, port or b.port, b.host
        else:
            target_host = cfg_host
            out(f"no board answered; trying {cfg_host} (use --host to pick another)")
    target_port = target_port or cfg_port

    out("On the board: Settings > Computer > Pair a computer.")
    code = re.sub(r"\s", "", ask("Code shown on the board: "))
    if not CODE.match(code):
        out("the code is the six digits on the board's screen")
        return 2
    try:
        os_name = load_providers().os_name
    except Exception:
        os_name = platform.system().lower()
    try:
        token = asyncio.run(request_token(target_host, target_port, code, name or computer_name(),
                                          __version__, os_name))
    except PairError as e:
        out(f"pairing failed: {e}")
        return 1
    except (OSError, asyncio.TimeoutError) as e:
        out(f"couldn't reach the board at {target_host}:{target_port}: {e}")
        return 1
    try:
        save(token)
    except Exception as e:
        # The token is never printed, even now: pairing again is cheap.
        out(f"paired, but the token couldn't be saved to the OS keychain ({type(e).__name__}: {e}). "
            "Fix the keychain and run `bureau pair` again.")
        return 1
    out("paired. The token is in the OS keychain.")
    if found_host and found_host.lower() != cfg_host.lower():
        out(f"note: config.toml says host = \"{cfg_host}\" but this board is {found_host}: "
            f"set [board] host = \"{found_host}\" (run `bureau init` first if there is no config).")
    out("Start the companion with `bureau run` (or `bureau autostart --enable`).")
    return 0
