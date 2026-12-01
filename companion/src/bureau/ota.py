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

import json
import re
import struct
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

from . import tls
from .protocol import printable

# The board is on the LAN: straight to it, never through the system's proxy (urlopen would
# use one, and hand it the token and the image). With the board's certificate saved (`bureau
# pair`), over https trusting that certificate alone (tls.py); never plain http then.
_direct = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def _unreachable(host: str, e: BaseException, what: str = "can't reach the board") -> str:
    if tls.is_changed(e):
        return tls.CHANGED_HINT
    return f"{what} at {host} ({printable(getattr(e, 'reason', e), 120)})"

ESP_IMAGE_MAGIC = 0xE9   # first byte of every ESP32 application image
SIG_SECTOR = 4096        # a signed image ends with one sector of signature blocks
SIG_MAGIC, SIG_RSA = 0xE7, 0x02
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


def _call(method: str, url: str, headers: dict[str, str], data: bytes | None = None,
          timeout: float | None = None, opener=None) -> tuple[int, str]:
    """(status, body). HTTP errors are returned, not raised; a board that can't be reached raises
    urllib.error.URLError / OSError."""
    req = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        with (opener or _direct).open(req, timeout=CALL_TIMEOUT_S if timeout is None else timeout) as resp:
            return resp.status, printable(resp.read(2048).decode(errors="replace"), 400)
    except urllib.error.HTTPError as e:
        return e.code, printable(e.read(2048).decode(errors="replace"), 400)


def _ascii(text: str) -> str:
    return text.encode("ascii", "replace").decode()


def ask_board(host: str, port: int, token: str, *, version: str = "", computer: str = "",
              force: bool = False, source: str = "", on_wait: Callable[[], None] | None = None,
              sleep: Callable[[float], None] = time.sleep, clock: Callable[[], float] = time.monotonic,
              opener=None, cert: str = "", tls_port: int = tls.TLS_PORT) -> Asked:
    """Steps 1 and 2: asks the board and waits for the tap. `source="github"` words the board's
    question as an update found online. `cert`: the board's saved certificate (https). Blocking."""
    base = tls.base_url(host, port, cert, tls_port)
    opener = opener or (tls.opener(cert) if cert else None)
    headers = {"X-Bureau-Token": token}
    if computer:
        headers["X-Bureau-Computer"] = _ascii(computer)
    if version:
        headers["X-Bureau-Version"] = _ascii(version)
    if force:
        headers["X-Bureau-Force"] = "1"
    if source:
        headers["X-Bureau-Source"] = source
    try:
        status, body = _call("POST", f"{base}/update/request", headers, b"", opener=opener)
    except (OSError, urllib.error.URLError) as e:
        if tls.is_changed(e) or tls.is_changed(getattr(e, "reason", None)):
            return Asked("error", message=tls.CHANGED_HINT)
        return Asked("unreachable", message=_unreachable(base.split("//", 1)[1], e))
    if status == 404:
        return Asked("unsupported")
    if status == 409:
        return Asked("busy", message="another update is waiting for an answer on the board")
    if status == 429:
        return Asked("cooldown", message="the board refused a moment ago; try again in a little while")
    if status != 200:
        return Asked("error", message=f"the board answered {status} {body.strip()}")
    try:
        reply = json.loads(body)
        grant, state = str(reply["id"]), str(reply["state"])
        wait_s = float(reply.get("wait_s", 60))
    except (ValueError, KeyError, TypeError):
        return Asked("error", message="the board's answer made no sense")
    if state == "allowed":
        return Asked("allowed", grant)
    deadline = clock() + wait_s + ASK_SLACK_S
    told = False
    while clock() < deadline:
        if not told and on_wait:
            told = True
            on_wait()
        sleep(POLL_S)
        try:
            status, body = _call("GET", f"{base}/update/status", {**headers, "X-Bureau-Grant": grant}, opener=opener)
        except (OSError, urllib.error.URLError) as e:
            return Asked("unreachable", message=f"lost the board while waiting ({printable(getattr(e, 'reason', e), 120)})")
        if status != 200:
            return Asked("error", message=f"the board answered {status} {body.strip()}")
        try:
            state = str(json.loads(body).get("state"))
        except (ValueError, AttributeError):
            return Asked("error", message="the board's answer made no sense")
        if state == "allowed":
            return Asked("allowed", grant)
        if state == "denied":
            return Asked("denied", message=REFUSED)
        if state == "timeout":
            return Asked("timeout", message=NO_ANSWER)
        if state != "asking":
            return Asked("error", message="the board forgot the question; try again")
    return Asked("timeout", message=NO_ANSWER)


def post_image(host: str, port: int, token: str, image: bytes, *, grant: str = "", force: bool = False,
               timeout: float = 180, opener=None, cert: str = "", tls_port: int = tls.TLS_PORT) -> tuple[bool, str]:
    """Step 3. (ok, what the board said)."""
    base = tls.base_url(host, port, cert, tls_port)
    opener = opener or (tls.opener(cert) if cert else None)
    headers = {"X-Bureau-Token": token, "Content-Type": "application/octet-stream"}
    if force:
        headers["X-Bureau-Force"] = "1"   # install even if older than the board's firmware
    if grant:
        headers["X-Bureau-Grant"] = grant
    try:
        status, body = _call("POST", f"{base}/update", headers, image, timeout=timeout, opener=opener)
    except Exception as e:
        if tls.is_changed(e) or tls.is_changed(getattr(e, "reason", None)):
            return False, f"update failed: {tls.CHANGED_HINT}"
        return False, f"update failed: {printable(getattr(e, 'reason', e), 200)}"
    text = body.strip()
    if 200 <= status < 300:
        return True, text or "done"
    return False, f"the board refused the update: {status} {text}"


def send_update(host: str, port: int, token: str, path: str, force: bool = False, *,
                cert: str = "", tls_port: int = tls.TLS_PORT) -> bool:
    try:
        image = Path(path).read_bytes()
    except OSError as e:
        print(f"can't read {path}: {e}")
        return False
    if not image or image[0] != ESP_IMAGE_MAGIC:
        print(f"{path} doesn't look like ESP32 firmware (expected bureau.bin from the firmware build)")
        return False
    if not token:
        print("no board token set; run `bureau pair` first")
        return False
    if not is_signed(image):
        print("note: this image is not signed. Boards running signed-update firmware refuse it "
              "(see docs/SECURITY.md); others accept it.")
    from .pairing import computer_name
    from .protocol import clip_utf8

    asked = ask_board(host, port, token, version=image_version(image) or "", force=force,
                      computer=clip_utf8(computer_name(), 31), cert=cert, tls_port=tls_port,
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
    print(f"sending {len(image) / 1024:.0f} KB to {host}; the screen shows progress...")
    ok, message = post_image(host, port, token, image, grant=asked.grant, force=force, cert=cert, tls_port=tls_port)
    print(message)
    return ok
