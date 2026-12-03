"""`bureau pair`: pair this computer with a board instead of typing a shared token.

1. The board shows a 6-digit code (Settings > Computer > Pair a computer, or by
   itself while nothing can sign in to it).
2. This finds the board on the network (mDNS `_bureau._tcp`, else the
   configured host), asks for the code, and sends `pair` over the WebSocket.
3. The board answers `paired` with a fresh random token, which goes into the
   OS keychain exactly like `bureau set-token` would put it there.

A board that speaks TLS (its mDNS record says `tls=<port>`, or it answers on the configured
`tls_port`) is paired over wss://: the companion first shows the fingerprint of the certificate
it was given and asks the person to compare it with the board's screen, then pairs trusting that
certificate alone and saves it next to config.toml (tls.py). Pairing over ws:// requires
explicit consent with `--plaintext`.

See PROTOCOL.md ("Pairing"). Standard library only, apart from websockets.
"""

from __future__ import annotations

import asyncio
import inspect
import json
import os
import platform
import random
import re
import select
import socket
import struct
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

from . import protocol, tls
from .board import BoardLink, CredentialError, certificate_changed, validate_token
from .paths import config_dir
from .single_instance import InstanceLock
from .protocol import printable

CODE = re.compile(r"[0-9]{6}")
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
    tls_port: int = 0   # its HTTPS port from the `tls` TXT entry; 0: it doesn't say (older firmware)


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
    PTR -> target name, SRV -> (port, target), A -> dotted address, TXT -> {key: value}.
    Malformed packets give []."""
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
            elif rtype == 16:
                out.append((name.lower(), 16, _txt(packet[rdata_at:pos])))
        return out
    except (ValueError, struct.error, IndexError):
        return []


def _txt(rdata: bytes) -> dict[str, str]:
    """A TXT record's `key=value` strings (printable, short). Anything odd is skipped."""
    out: dict[str, str] = {}
    i = 0
    while i < len(rdata) and len(out) < 16:
        n = rdata[i]
        item = rdata[i + 1:i + 1 + n].decode("ascii", "replace")
        i += 1 + n
        if "=" in item:
            k, v = item.split("=", 1)
            out[printable(k, 16).lower()] = printable(v, 32)
    return out


def _port(text: object) -> int:
    return int(text) if isinstance(text, str) and text.isdigit() and 0 < int(text) < 65536 else 0


def boards_from(records: list[tuple[str, int, object]]) -> list[Board]:
    ptr = [v for n, t, v in records if t == 12 and n == SERVICE.lower()]
    srv = {n: v for n, t, v in records if t == 33}
    addr = {n.lower(): v for n, t, v in records if t == 1}
    txt = {n: v for n, t, v in records if t == 16 and isinstance(v, dict)}
    found: dict[str, Board] = {}
    for inst in ptr:
        assert isinstance(inst, str)
        port, target = srv.get(inst.lower(), (80, ""))
        host = str(target).rstrip(".") or inst.split(".")[0].lower() + ".local"
        name = inst[: -len(SERVICE) - 1] if inst.lower().endswith("." + SERVICE.lower()) else inst
        # Names from any host on the LAN: printable only before they are shown.
        found[host] = Board(name=printable(name, 63), host=printable(host, 255), port=int(port),
                            address=printable(addr.get(host.lower(), ""), 15),
                            tls_port=_port(txt.get(inst.lower(), {}).get("tls")))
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
    return json.dumps({"v": protocol.VERSION, "type": "pair", "data": {
        "code": code, "companion": {"name": name, "version": version, "os": os_name}}},
        separators=(",", ":"))


async def request_token(link: BoardLink, code: str, name: str, version: str, os_name: str,
                        timeout: float = PAIR_TIMEOUT_S) -> str:
    """Sends `pair` and returns the token from `paired`. Raises PairError or OSError. A link with
    a certificate (the board's, which the person checked) goes over wss:// trusting it alone."""
    import websockets

    from . import protocol

    if not CODE.fullmatch(code):
        raise PairError("bad_code", "the code is six digits")
    # The link connects straight to the board, never through the system's proxy (the token comes back in it).
    async with websockets.connect(link.url, open_timeout=timeout, max_size=65536,
                                  **link.connect_args(pairing=True)) as ws:
        await ws.send(pair_message(code, name, version, os_name))
        try:
            raw = await asyncio.wait_for(ws.recv(), timeout)
        except websockets.ConnectionClosed:
            # The board hangs up without a word right after a wrong guess (rate limit).
            raise PairError("busy", "the board hung up: wait a second and try again") from None
    try:
        reply = protocol.decode(raw)
    except protocol.ProtocolError:
        raise PairError("bad_reply", "unexpected answer from the board") from None
    if reply.type == "error":
        error = reply.data.get("code")
        if isinstance(error, str) and error in ERRORS:
            raise PairError(error)
        raise PairError("board_error", "the board refused the pairing request")
    token = reply.data.get("token")
    if reply.type != "paired" or not isinstance(token, str) or not TOKEN.fullmatch(token):
        raise PairError("bad_reply", "unexpected answer from the board")
    return token


def computer_name() -> str:
    name = (platform.node() or os.environ.get("COMPUTERNAME") or "computer").split(".")[0]
    return name[:31] or "computer"


def _save_pairing(token: str, cert: str, *, save, save_cert, load_cert, forget_cert, out) -> bool:
    from . import config

    with InstanceLock(config_dir() / "pairing.lock") as lock:
        path, backup = tls.cert_path(), None
        invalid_pin = False
        try:
            if not lock.acquire():
                out("another process is saving board credentials; run `bureau pair` again")
                return False
            try:
                previous = load_cert()
            except tls.CertError:
                if load_cert is not tls.load_cert or not (path.is_file() or path.is_symlink()):
                    raise
                previous, invalid_pin = "", True
            if save is None:
                # Seal older credentials before touching the pin. This covers interruption after
                # the pin replace as well as readers in another running companion.
                try:
                    old = config.stored_board_credential()
                except config.MalformedBoardCredential:
                    old = None
                if old and old.token and old.transport == "legacy":
                    try:
                        validate_token(old.token)
                    except CredentialError:
                        pass   # The invalid token already fails closed.
                    else:
                        if invalid_pin:
                            # An unreadable legacy TLS pin must stay unusable during recovery.
                            config.store_board_credential(config.BoardCredential(old.token, "tls", "0" * 64))
                        else:
                            config.set_board_credential(old.token, previous)
            if invalid_pin:
                with tempfile.NamedTemporaryFile(dir=path.parent, prefix=f".{path.name}.",
                                                 suffix=".backup", delete=False) as f:
                    temp = Path(f.name)
                try:
                    os.replace(path, temp)
                except OSError:
                    temp.unlink(missing_ok=True)
                    raise
                backup = temp
            if cert:
                save_cert(cert)
            else:
                forget_cert()
        except Exception as e:
            if backup is not None:
                try:
                    os.replace(backup, path)
                except OSError:
                    out("the previous certificate couldn't be restored")
            out(f"paired, but the board credentials couldn't be prepared ({type(e).__name__}). "
                "Check the config folder and keychain, then run `bureau pair` again.")
            return False
        try:
            if save is None:
                config.set_board_credential(token, cert)
            else:
                try:
                    inspect.signature(save).bind(token, cert_pem=cert)
                except (TypeError, ValueError):
                    save(token)
                else:
                    save(token, cert_pem=cert)
        except Exception as e:
            try:
                if backup is not None:
                    os.replace(backup, path)
                elif previous:
                    save_cert(previous)
                else:
                    forget_cert()
            except Exception:
                out("the previous certificate couldn't be restored")
            out(f"paired, but the token couldn't be saved to the OS keychain ({type(e).__name__}). "
                "Fix the keychain and run `bureau pair` again.")
            return False
        if backup is not None:
            try:
                backup.unlink()
            except OSError:
                out("the previous unusable certificate remains in a backup file")
    return True


def run(host: str | None, port: int | None, cfg_host: str, cfg_port: int, name: str | None,
        ask=input, save=None, find=discover, out=print, *, cfg_tls_port: int = tls.TLS_PORT,
        peek=tls.peek_certificate, save_cert=tls.save_cert, forget_cert=tls.forget_cert,
        load_cert=tls.load_cert, plaintext: bool = False) -> int:
    """The `bureau pair` command. Returns the exit code. `ask`, `save`, `find`, `out`, `peek`,
    `save_cert`, `forget_cert` and `load_cert` are replaceable for tests. `plaintext` explicitly
    allows pairing without TLS."""
    from . import __version__
    from .providers import load as load_providers

    target_host, target_port = host, port
    found_host = ""
    # Probe the configured port even when mDNS omits the TLS TXT entry.
    tls_port, tls_said = cfg_tls_port, False
    if not target_host:
        out("looking for boards on this network...")
        boards = find()
        if len(boards) == 1:
            b = boards[0]
            target_host, target_port, found_host = b.address or b.host, port or b.port, b.host
            tls_port, tls_said = b.tls_port or cfg_tls_port, bool(b.tls_port)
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
            tls_port, tls_said = b.tls_port or cfg_tls_port, bool(b.tls_port)
        else:
            target_host = cfg_host
            out(f"no board answered; trying {cfg_host} (use --host to pick another)")
    target_port = target_port or cfg_port

    out("On the board: Settings > Computer > Pair a computer.")
    cert = ""
    if tls_port:
        try:
            cert = peek(target_host, tls_port)
            tls.cert_sha256(cert)
            tls.board_context(cert)
        except (OSError, ValueError) as e:
            if tls_said and not plaintext:
                out(f"the board says it speaks TLS on port {tls_port} but that failed ({printable(e, 120)}): "
                    "not pairing without encryption. Check the network and try again.")
                return 1
            out(f"no TLS answer from {target_host}:{tls_port}.")
            cert = ""
    if not cert:
        if not plaintext:
            out("pairing requires TLS. Check the board's address and network, or explicitly allow "
                "an older board with `bureau pair --plaintext`.")
            return 1
        out("warning: pairing WITHOUT encryption (--plaintext). The token will travel in clear on this network.")
    if cert:
        out(f"The board's fingerprint here: {tls.fingerprint(cert)}")
        if ask("Does the board's screen show the same fingerprint? [y/N] ").strip().lower() not in ("y", "yes"):
            out("not paired. If the fingerprints differ, something on this network may be standing between "
                "this computer and the board: pair from another network, or check the board's address.")
            return 1
    code = re.sub(r"\s", "", ask("Code shown on the board: "))
    if not CODE.fullmatch(code):
        out("the code is the six digits on the board's screen")
        return 2
    try:
        os_name = load_providers().os_name
    except Exception:
        os_name = platform.system().lower()
    try:
        link = BoardLink(target_host, target_port, tls_port, cert=cert)
        token = asyncio.run(request_token(link, code, name or computer_name(), __version__, os_name))
    except PairError as e:
        out(f"pairing failed: {e}")
        return 1
    except protocol.ProtocolError as e:
        out(f"pairing failed: the board's answer made no sense ({printable(e, 120)})")
        return 1
    except (OSError, asyncio.TimeoutError) as e:
        if certificate_changed(e):
            out(f"pairing failed: the board's certificate changed during pairing ({printable(e, 120)})")
            return 1
        out(f"couldn't reach the board at {link.host}:{link.active_port}: {e}")
        return 1
    if not _save_pairing(token, cert, save=save, save_cert=save_cert, load_cert=load_cert,
                         forget_cert=forget_cert, out=out):
        return 1
    out("paired over an encrypted connection; the token is in the OS keychain and the board's certificate "
        "next to config.toml." if cert else "paired. The token is in the OS keychain.")
    if cert and tls_port != cfg_tls_port:
        out(f"note: this board speaks TLS on port {tls_port}: set [board] tls_port = {tls_port} in config.toml.")
    if found_host and found_host.lower() != cfg_host.lower():
        out(f"note: config.toml says host = \"{cfg_host}\" but this board is {found_host}: "
            f"set [board] host = \"{found_host}\" (run `bureau init` first if there is no config).")
    out("Start the companion with `bureau run` (or `bureau autostart --enable`).")
    return 0
