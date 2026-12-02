"""Send new firmware to the board over Wi-Fi: `bureau update bureau.bin`.

The board asks its owner first. A firmware update is a three-step conversation, none of which
holds a connection open while someone decides:

1. `POST /update/request` says who is asking and which version; the board puts "Allow?" on its
   screen and answers with an id.
2. `GET /update/status` (about once a second) until the answer is Allow, Deny or nobody.
3. `POST /update` with the image and that id (`X-Bureau-Grant`): the board writes it to its
   spare firmware slot and restarts into it. If the new firmware can't get back onto Wi-Fi,
   the board returns to the old one at its next restart.

A board whose firmware is older than this question answers 404 to step 1: the image is then
sent as before (and that board shows no question). Nothing is ever queued: if the board can't be
reached this says so and exits.
"""

from __future__ import annotations

import base64
import hashlib
import http.client
import json
import math
import re
import struct
import threading
import time
import zlib
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

from . import redact, tls
from .board import AuthError, BoardLink, CredentialError, certificate_changed
from .protocol import printable

# The board is on the LAN: the Board link goes straight to it, never through the system's proxy
# (urlopen would use one, and hand it the token and the image), and over https trusting the
# board's saved certificate alone once there is one (board.py, tls.py).


def _error(link: BoardLink, e: BaseException) -> str:
    if certificate_changed(e):
        return tls.CHANGED_HINT
    return _board_text(link, getattr(e, "reason", e))


def _board_text(link: BoardLink, text: object) -> str:
    return printable(redact.scrub(text, [link.token]), 200).strip()

ESP_IMAGE_MAGIC = 0xE9   # first byte of every ESP32 application image
SIG_SECTOR = 4096        # a signed image ends with one sector of signature blocks
SIG_MAGIC, SIG_RSA = 0xE7, 0x02
SIG_BLOCK_SIZE = 1216
GRANT = re.compile(r"[0-9a-f]{16}")
SHA256 = re.compile(r"[0-9a-f]{64}")
DESC_OFFSET = 24 + 8     # esp_image_header_t + the first esp_image_segment_header_t: then esp_app_desc_t
POLL_S = 1.0
CALL_TIMEOUT_S = 10.0   # one short request to the board (not the image)
ASK_SLACK_S = 15.0       # beyond the board's own limit (`wait_s`), in case a poll or two was slow
NO_ANSWER = "nobody answered on the board"
REFUSED = "refused on the board"


def is_signed(image: bytes) -> bool:
    """True if the image carries an ESP-IDF Secure Boot V2 (RSA) signature sector, as
    `firmware/tools/signing.sh sign` appends. Only the board can tell whether the key is right."""
    return (len(image) >= 2 * SIG_SECTOR and len(image) % SIG_SECTOR == 0
            and image[-SIG_SECTOR] == SIG_MAGIC and image[-SIG_SECTOR + 1] == SIG_RSA)


def _der_field(data: bytes, tag: int) -> tuple[bytes, bytes]:
    """Read one definite-length DER field from a bounded public key."""
    if len(data) < 2 or data[0] != tag:
        raise ValueError("invalid RSA public key")
    offset, size = 2, data[1]
    if size & 0x80:
        count = size & 0x7f
        if not 1 <= count <= 2 or len(data) < 2 + count or not data[2]:
            raise ValueError("invalid DER length")
        offset += count
        size = int.from_bytes(data[2:offset], "big")
        if size < 128:
            raise ValueError("invalid DER length")
    if offset + size > len(data):
        raise ValueError("truncated RSA public key")
    return data[offset:offset + size], data[offset + size:]


def _rsa_public_key(pem: str) -> tuple[int, int]:
    # ESP-IDF's espsecure exports SubjectPublicKeyInfo. Also accept PKCS#1 public keys.
    if len(pem) > 8192:
        raise ValueError("invalid RSA public key PEM")
    match = re.fullmatch(r"-----BEGIN (PUBLIC KEY|RSA PUBLIC KEY)-----\s+([A-Za-z0-9+/=\s]+)"
                         r"-----END \1-----", pem.strip(), re.ASCII)
    if not match:
        raise ValueError("invalid RSA public key PEM")
    body, rest = _der_field(base64.b64decode("".join(match[2].split()), validate=True), 0x30)
    if rest:
        raise ValueError("trailing data in RSA public key")
    if match[1] == "PUBLIC KEY":
        algorithm, body = _der_field(body, 0x30)
        rsa_oid = bytes.fromhex("06092a864886f70d010101")
        bits, rest = _der_field(body, 0x03)
        if algorithm not in (rsa_oid, rsa_oid + b"\x05\x00") or rest or not bits.startswith(b"\0"):
            raise ValueError("invalid RSA algorithm identifier")
        body, rest = _der_field(bits[1:], 0x30)
        if rest:
            raise ValueError("trailing data in RSA public key")
    modulus, body = _der_field(body, 0x02)
    exponent, rest = _der_field(body, 0x02)
    n, e = int.from_bytes(modulus, "big", signed=True), int.from_bytes(exponent, "big", signed=True)
    if rest or n.bit_length() != 3072 or n <= 0 or n % 2 == 0 or not 3 <= e < 2**32 or e % 2 == 0:
        raise ValueError("expected an RSA-3072 public key")
    return n, e


def _verify_pss(signature: bytes, digest: bytes, n: int, e: int) -> bool:
    # RFC 8017 EMSA-PSS-VERIFY, fixed to Secure Boot V2's RSA-3072/SHA-256/32-byte salt.
    s = int.from_bytes(signature, "little")
    if s >= n:
        return False
    encoded = pow(s, e, n).to_bytes(384, "big")
    if encoded[-1] != 0xbc or encoded[0] & 0x80:
        return False
    masked, h = encoded[:-33], encoded[-33:-1]
    mask = b"".join(hashlib.sha256(h + i.to_bytes(4, "big")).digest()
                    for i in range((len(masked) + 31) // 32))
    db = bytearray(a ^ b for a, b in zip(masked, mask))
    db[0] &= 0x7f
    if db[:-32] != bytes(len(db) - 33) + b"\x01":
        return False
    return h == hashlib.sha256(bytes(8) + digest + db[-32:]).digest()


def verify_rsa_signature(image: bytes, pubkey_pem: str) -> bool:
    """Verify one of the ESP-IDF Secure Boot V2 signature blocks against the pinned RSA key."""
    if len(image) < 2 * SIG_SECTOR or len(image) % SIG_SECTOR:
        return False
    try:
        n, e = _rsa_public_key(pubkey_pem)
    except ValueError:
        return False
    digest = hashlib.sha256(memoryview(image)[:-SIG_SECTOR]).digest()
    # The board's key digest covers these derived Montgomery parameters as well as n and e.
    key = struct.pack("<384sI384sI", n.to_bytes(384, "little"), e,
                      pow(2, 6144, n).to_bytes(384, "little"), -pow(n, -1, 2**32) % 2**32)
    start = len(image) - SIG_SECTOR
    for offset in range(start, start + 3 * SIG_BLOCK_SIZE, SIG_BLOCK_SIZE):
        block = image[offset:offset + SIG_BLOCK_SIZE]
        if (block[:4] == bytes((SIG_MAGIC, SIG_RSA, 0, 0)) and block[4:36] == digest
                and block[36:812] == key
                and zlib.crc32(block[:1196]) == struct.unpack_from("<I", block, 1196)[0]
                and _verify_pss(block[812:1196], digest, n, e)):
            return True
    return False


def image_version(image: bytes) -> str | None:
    """The firmware version inside an image (its esp_app_desc_t), or None if it has none."""
    # magic u32, secure_version u32, reserv1 u32 x2, version char[32], project_name char[32]
    if len(image) < DESC_OFFSET + 80 or image[0] != ESP_IMAGE_MAGIC:
        return None
    magic = struct.unpack_from("<I", image, DESC_OFFSET)[0]
    if magic != 0xABCD5432:
        return None
    raw = image[DESC_OFFSET + 16:DESC_OFFSET + 48].split(b"\0", 1)[0]
    text = raw.decode("ascii", "replace")
    return text if re.fullmatch(r"[0-9A-Za-z.+_-]{1,31}", text) else None


@dataclass
class Asked:
    """How a request to install firmware ended. `kind`: allowed (send with `grant`), denied,
    timeout, busy, cooldown, unsupported (an older board, which doesn't ask), unreachable, error."""
    kind: str
    grant: str = ""
    message: str = ""


def _call(link: BoardLink, method: str, path: str, headers: dict[str, str], data: bytes | None = None,
          timeout: float | None = None, opener=None) -> tuple[int, str]:
    """(status, body). HTTP errors are returned, not raised; a board that can't be reached raises
    urllib.error.URLError / OSError."""
    status, body = link.request(method, path, headers=headers, data=data, opener=opener,
                                timeout=CALL_TIMEOUT_S if timeout is None else timeout)
    return status, body[:2048].decode(errors="replace")


def _ascii(text: str) -> str:
    return text.encode("ascii", "replace").decode()


def _cancelled(cancel: threading.Event | None) -> bool:
    return cancel is not None and cancel.is_set()


def _wait_seconds(value: object) -> float:
    try:
        wait = float(value) if not isinstance(value, bool) else 60.0
    except (ValueError, TypeError, OverflowError):
        return 60.0
    return min(120.0, max(1.0, wait)) if math.isfinite(wait) else 60.0


def ask_board(link: BoardLink, *, version: str = "", computer: str = "",
              force: bool = False, source: str = "", on_wait: Callable[[], None] | None = None,
              sleep: Callable[[float], None] = time.sleep, clock: Callable[[], float] = time.monotonic,
              opener=None, sha256: str | None = None, cancel: threading.Event | None = None) -> Asked:
    """Steps 1 and 2: asks the board and waits for the tap. `source="github"` words the board's
    question as an update found online. Blocking."""
    headers: dict[str, str] = {}
    if any(not c.isprintable() for value in (version, computer, source) for c in value):
        return Asked("error", message="invalid character in update request header")
    if sha256 is not None:
        if not SHA256.fullmatch(sha256):
            return Asked("error", message="invalid update SHA-256")
        headers["X-Bureau-Sha256"] = sha256
    if computer:
        headers["X-Bureau-Computer"] = _ascii(computer)
    if version:
        headers["X-Bureau-Version"] = _ascii(version)
    if force:
        headers["X-Bureau-Force"] = "1"
    if source:
        headers["X-Bureau-Source"] = source
    if _cancelled(cancel):
        return Asked("cancelled")
    try:
        status, body = _call(link, "POST", "/update/request", headers, b"", opener=opener)
    except (CredentialError, AuthError) as e:
        return Asked("error", message=str(e))
    except (OSError, http.client.HTTPException) as e:
        if certificate_changed(e):
            return Asked("error", message=tls.CHANGED_HINT)
        return Asked("unreachable", message=f"can't reach the board at {link.host} ({_error(link, e)})")
    if _cancelled(cancel):
        return Asked("cancelled")
    if status == 404:
        return Asked("unsupported")
    if status == 409:
        return Asked("busy", message="another update is waiting for an answer on the board")
    if status == 429:
        return Asked("cooldown", message="the board refused a moment ago; try again in a little while")
    if status != 200:
        return Asked("error", message=f"the board answered {status} {_board_text(link, body)}")
    try:
        reply = json.loads(body)
        grant, state = reply["id"], reply["state"]
        wait_s = _wait_seconds(reply.get("wait_s"))
        if not isinstance(grant, str) or not GRANT.fullmatch(grant):
            return Asked("error", message="the board returned an invalid update grant")
    except (ValueError, KeyError, TypeError, RecursionError):
        return Asked("error", message="the board's answer made no sense")
    deadline = clock() + wait_s + ASK_SLACK_S
    told = False
    while not _cancelled(cancel):
        if state == "allowed":
            return Asked("allowed", grant)
        if state == "denied":
            return Asked("denied", message=REFUSED)
        if state == "timeout" or clock() >= deadline:
            return Asked("timeout", message=NO_ANSWER)
        if state != "asking":
            return Asked("error", message="the board forgot the question; try again")
        if not told and on_wait:
            told = True
            on_wait()
        if _cancelled(cancel):
            break
        if cancel is not None and sleep is time.sleep:
            cancel.wait(POLL_S)
        else:
            sleep(POLL_S)
        if _cancelled(cancel):
            break
        try:
            status, body = _call(link, "GET", "/update/status", {**headers, "X-Bureau-Grant": grant}, opener=opener)
        except (OSError, http.client.HTTPException, CredentialError, AuthError) as e:
            return Asked("unreachable", message=f"lost the board while waiting ({_error(link, e)})")
        if status != 200:
            return Asked("error", message=f"the board answered {status} {_board_text(link, body)}")
        try:
            state = str(json.loads(body).get("state"))
        except (ValueError, AttributeError, RecursionError):
            return Asked("error", message="the board's answer made no sense")
    return Asked("cancelled")


@dataclass(frozen=True)
class UploadResult:
    kind: str   # installed, rejected (4xx), failed (transport/5xx), cancelled
    message: str = ""


def post_image(link: BoardLink, image: bytes, *, grant: str = "", force: bool = False,
               timeout: float = 180, opener=None, cancel: threading.Event | None = None) -> UploadResult:
    """Step 3. Distinguish a board rejection from a transport failure."""
    headers = {"Content-Type": "application/octet-stream"}
    if force:
        headers["X-Bureau-Force"] = "1"   # install even if older than the board's firmware
    if grant:
        if not GRANT.fullmatch(grant):
            return UploadResult("failed", "invalid update grant")
        headers["X-Bureau-Grant"] = grant
    if _cancelled(cancel):
        return UploadResult("cancelled")
    try:
        status, body = _call(link, "POST", "/update", headers, image, timeout=timeout, opener=opener)
    except (OSError, http.client.HTTPException, AuthError, CredentialError) as e:
        return UploadResult("failed", f"update failed: {_error(link, e)}")
    text = _board_text(link, body)
    if 200 <= status < 300:
        return UploadResult("installed", text or "done")
    if 400 <= status < 500:
        return UploadResult("rejected", f"the board refused the update: {status} {text}")
    return UploadResult("failed", f"update failed: the board answered {status} {text}")


def send_update(link: BoardLink, path: str, force: bool = False) -> bool:
    try:
        image = Path(path).read_bytes()
    except OSError as e:
        print(f"can't read {path}: {e}")
        return False
    if not image or image[0] != ESP_IMAGE_MAGIC:
        print(f"{path} doesn't look like ESP32 firmware (expected bureau.bin from the firmware build)")
        return False
    if not link.token and not link.credential_error:
        print("no board token set; run `bureau pair` first")
        return False
    if not is_signed(image):
        print("note: this image is not signed. Boards running signed-update firmware refuse it "
              "(see docs/SECURITY.md); others accept it.")
    from .pairing import computer_name
    from .protocol import clip_utf8

    asked = ask_board(link, version=image_version(image) or "", force=force,
                      computer=clip_utf8(computer_name(), 31),
                      sha256=hashlib.sha256(image).hexdigest(),
                      on_wait=lambda: print("waiting for you to tap Allow on the board (60 s)..."))
    if asked.kind == "unreachable":
        print(f"{asked.message}. Nothing was sent or queued: check that it is on and on this network, "
              "then run the command again.")
        return False
    if asked.kind in ("denied", "timeout", "busy", "cooldown", "error"):
        print(f"update not started: {asked.message}")
        return False
    if asked.kind == "unsupported":
        print("note: this board's firmware is from before updates asked for a tap; sending directly.")
    else:
        print("allowed on the board.")
    print(f"sending {len(image) / 1024:.0f} KB to {link.host}; the screen shows progress...")
    result = post_image(link, image, grant=asked.grant, force=force)
    print(result.message)
    return result.kind == "installed"
