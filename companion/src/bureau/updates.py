"""Firmware updates found on GitHub Releases: `bureau check-update`, and the offer the companion
makes to the board a few times a day.

What this does and never does:

- It looks at the newest release that carries `bureau.bin` (`RELEASES_REPO`, or `[updates] repo`
  in config.toml; companion releases in the same repository are passed over) and offers only a
  version strictly newer than the board's. Never a downgrade, never the same.
- It never installs by itself. The offer is the board's own "Update available ... Install now?"
  question (ota.ask_board, `X-Bureau-Source: github`); only after someone taps Install on the
  board is the image downloaded, and then sent through the usual update path. Not now is
  remembered per version (updates-state.json next to config.toml), so the board isn't nagged.
- The image comes from github.com (or the hosts it redirects to) over TLS that is verified, capped
  in size, and checked against the release's SHA-256. The system's proxy is
  honoured for this internet download; the board itself is always reached directly (ota.py).
- A configured signing public key requires a valid ESP Secure Boot V2 signature before upload.
"""

from __future__ import annotations

import asyncio
import json
import logging
import random
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable

from . import ota, releases
from .board import BoardLink
from .config import RELEASES_REPO  # re-exported: updates.RELEASES_REPO
from .paths import atomic_write_text, config_dir
from .protocol import printable
from .providers.common.net import Backoff

log = logging.getLogger(__name__)

API = releases.API
ASSET_NAME = "bureau.bin"
STATE_FILE = "updates-state.json"
MAX_IMAGE_BYTES = 7 * 2**20        # a firmware slot (partitions.csv)
RETRY_S, RETRY_CAP_S = 300.0, 3600.0
FIRST_CHECK_S = (30.0, 90.0)       # after connecting: let the board settle, and spread many companions out
JITTER = 0.1


# One rule each for GitHub, versions, hosts, tokens and checksums: releases.py.
NoRelease = releases.NoRelease
UpdateError = releases.ReleaseError
Release = releases.Release
Get = releases.Get


def fetch_latest(repo: str = RELEASES_REPO, token: str = "", get: Get = releases.http_get) -> Release:
    """The newest published release that carries the firmware. NoRelease when there is none;
    UpdateError / OSError when GitHub can't be asked. Blocking."""
    return releases.latest(repo, token, lambda name: name == ASSET_NAME, get, want=ASSET_NAME)


def download(rel: Release, get: Get = releases.http_get, token: str = "") -> bytes:
    """The release's image, checked: size cap, an ESP32 image, and its SHA-256 when one is published."""
    image = releases.download(rel, token, MAX_IMAGE_BYTES, get)
    if not image or image[0] != ota.ESP_IMAGE_MAGIC:
        raise UpdateError(f"{ASSET_NAME} in release {rel.tag} isn't ESP32 firmware")
    return image


# ---- what was declined --------------------------------------------------------------------------

class State:
    """Versions the owner declined, and when the board was last asked."""

    def __init__(self, path: Path | None = None, clock: Callable[[], float] = time.time) -> None:
        self.path = path or config_dir() / STATE_FILE
        self.clock = clock
        self.data: dict[str, Any] = {}
        try:
            data = json.loads(self.path.read_text(encoding="utf-8"))
            if isinstance(data, dict):
                self.data = data
        except (OSError, ValueError, RecursionError):
            pass

    def _save(self) -> None:
        try:
            atomic_write_text(self.path, json.dumps(self.data, indent=2) + "\n")
        except OSError as e:
            log.warning("couldn't save %s: %s", self.path.name, e)

    def declined(self, tag: str) -> bool:
        declined = self.data.get("declined")
        return isinstance(declined, list) and tag in declined

    def decline(self, tag: str) -> None:
        declined = self.data.get("declined")
        old = [t for t in declined if isinstance(t, str) and t != tag] if isinstance(declined, list) else []
        self.data["declined"] = (old + [tag])[-10:]
        self._save()

    def asked_recently(self, tag: str, within_s: float) -> bool:
        asked = self.data.get("asked")
        if not isinstance(asked, dict) or asked.get("tag") != tag:
            return False
        try:
            return 0 <= self.clock() - float(asked.get("at", 0)) < within_s
        except (ValueError, TypeError, OverflowError):
            return False

    def note_asked(self, tag: str) -> None:
        self.data["asked"] = {"tag": tag, "at": self.clock()}
        self._save()


# ---- the check, and the offer ------------------------------------------------------------------------

@dataclass
class Outcome:
    """What a pass did. `kind`: none (no release), current, declined, offered-later (asked
    recently), available (found, not offered: check-update), installed, denied, unanswered,
    refused (the board took the question but not the image), failed."""
    kind: str
    message: str = ""
    release: Release | None = None


class Updater:
    def __init__(self, link: BoardLink, *, repo: str = RELEASES_REPO, github_token: str = "",
                 state: State | None = None, interval_h: float = 6.0, computer: str = "",
                 get: Get = releases.http_get, opener=None, signing_pubkey_pem: str | None = None) -> None:
        self.link = link   # the board's address and credentials, read fresh at each use (board.py)
        self.repo, self.github_token = repo, github_token
        self.state = state or State()
        self.interval_s = max(1.0, interval_h) * 3600.0
        self.computer = computer
        self.get, self.opener = get, opener
        self.signing_pubkey_pem = signing_pubkey_pem
        self._in_flight = threading.Lock()

    def find(self, board_version: str | None) -> Outcome:
        """Looks, and never touches the board. `available` when a strictly newer release exists."""
        try:
            rel = fetch_latest(self.repo, self.github_token, self.get)
        except NoRelease as e:
            return Outcome("none", str(e))
        except (UpdateError, OSError) as e:
            return Outcome("failed", f"couldn't check for firmware: {printable(getattr(e, 'reason', e), 160)}")
        if board_version is None or releases.parse_version(board_version) is None:
            return Outcome("failed", f"the board's version is unknown, so nothing is offered (latest is {rel.tag})", rel)
        if not releases.is_newer(rel.tag, board_version):
            return Outcome("current", f"the board runs {board_version}; the newest firmware release is {rel.tag}", rel)
        if self.state.declined(rel.tag):
            return Outcome("declined", f"{rel.tag} is available; you said Not now to it", rel)
        return Outcome("available", f"{rel.tag} is available (the board runs {board_version})", rel)

    def offer(self, board_version: str | None, *, cancel: threading.Event | None = None,
              link: BoardLink | None = None) -> Outcome:
        """find(), then ask the board; download and install only after its Allow. Blocking."""
        if not self._in_flight.acquire(blocking=False):
            return Outcome("in-flight", "a firmware offer is still finishing")
        try:
            return self._offer(board_version, link or self.link.snapshot(), cancel or threading.Event())
        finally:
            self._in_flight.release()

    def _offer(self, board_version: str | None, link: BoardLink, cancel: threading.Event) -> Outcome:
        if cancel.is_set():
            return Outcome("cancelled")
        found = self.find(board_version)
        if cancel.is_set():
            return Outcome("cancelled")
        if found.kind != "available" or found.release is None:
            return found
        rel = found.release
        if not rel.sha256 or not releases.HEX64.fullmatch(rel.sha256):
            return Outcome("failed", f"release {rel.tag} has no valid SHA-256 checksum; refusing to offer it", rel)
        if self.state.asked_recently(rel.tag, self.interval_s):
            return Outcome("offered-later", f"asked about {rel.tag} a little while ago; not again yet", rel)
        asked = ota.ask_board(link, version=rel.version, computer=self.computer,
                              source="github", opener=self.opener, sha256=rel.sha256, cancel=cancel)
        if cancel.is_set() or asked.kind == "cancelled":
            return Outcome("cancelled")
        if asked.kind == "denied":
            self.state.decline(rel.tag)
            return Outcome("denied", f"Not now to {rel.tag}: won't ask about it again", rel)
        if asked.kind == "timeout":
            self.state.note_asked(rel.tag)
            return Outcome("unanswered", f"nobody answered on the board about {rel.tag}; will ask again later", rel)
        if asked.kind == "unsupported":
            return Outcome("failed", "this board's firmware can't ask for a tap yet: update it once by hand "
                                     "(`bureau update bureau.bin`); nothing is installed unasked", rel)
        if asked.kind != "allowed":
            return Outcome("failed", asked.message or "the board couldn't be asked", rel)
        # Someone tapped Install. Only now does anything come down from the internet.
        try:
            image = download(rel, self.get, self.github_token)
        except (UpdateError, OSError) as e:
            return Outcome("failed", f"couldn't download {rel.tag}: {printable(getattr(e, 'reason', e), 160)}", rel)
        if cancel.is_set():
            return Outcome("cancelled")
        theirs = ota.image_version(image)
        if not releases.is_newer(theirs, board_version):
            return Outcome("failed", f"the downloaded image says {theirs or 'no version'}, not newer than {board_version}: not sent", rel)
        if theirs != rel.version:
            return Outcome("failed", f"the downloaded image says {theirs}; expected {rel.version}", rel)
        if self.signing_pubkey_pem and not ota.verify_rsa_signature(image, self.signing_pubkey_pem):
            return Outcome("failed", f"{rel.tag} does not have a valid signature from the configured firmware key", rel)
        if not ota.is_signed(image):
            log.info("the release image isn't signed: a board running signed-update firmware will refuse it")
        posted = ota.post_image(link, image, grant=asked.grant, opener=self.opener, cancel=cancel)
        if posted.kind == "installed":
            return Outcome("installed", f"installed {rel.tag}; the board is restarting", rel)
        message = posted.message
        if posted.kind != "rejected":
            return Outcome(posted.kind, message, rel)
        if "signed" in message:
            message += (". A board running signed-update firmware only takes images signed with its own key, "
                        "and GitHub's release image isn't: sign and install it yourself (docs/SECURITY.md)")
        return Outcome("refused", message, rel)

    async def run(self, board_version: Callable[[], str | None], sleep=asyncio.sleep) -> None:
        """A session's background job: once soon after connecting, then every interval (a little
        jittered), sooner after a failure (Backoff). Returns only when cancelled."""
        backoff = Backoff(self.interval_s, RETRY_S, RETRY_CAP_S)
        cancel = threading.Event()
        link = self.link.snapshot()
        try:
            await sleep(random.uniform(*FIRST_CHECK_S))
            while True:
                out = await asyncio.to_thread(self.offer, board_version(), cancel=cancel, link=link)
                if out.kind == "in-flight":
                    delay = min(RETRY_S, 30.0)
                elif out.kind == "failed":
                    delay = backoff.failure()
                    log.warning("firmware update: %s (trying again in %.0f min)", out.message, delay / 60)
                else:
                    backoff.success()
                    delay = self.interval_s
                    level = (logging.WARNING if out.kind == "refused" else
                             logging.INFO if out.kind in ("installed", "denied", "unanswered", "available") else logging.DEBUG)
                    log.log(level, "firmware update: %s", out.message)
                await sleep(delay * random.uniform(1 - JITTER, 1 + JITTER))
        finally:
            cancel.set()


def check_update_main(cfg, board_version: str | None = None) -> int:
    """`bureau check-update`: prints what GitHub has and what the board runs; installs nothing and
    doesn't open a connection to the board (the running companion's last report has its version)."""
    from . import board_info

    source = "given"
    if not board_version:
        diag = board_info.read() or {}
        board_version = diag.get("firmware") if isinstance(diag.get("firmware"), str) else None
        source = "its last report to the companion"
    up = Updater(BoardLink.from_config(cfg), repo=cfg.updates.repo, github_token=cfg.github.token)
    out = up.find(board_version)
    print(f"releases from {cfg.updates.repo}")
    if board_version:
        print(f"board runs {printable(board_version, 32)} ({source})")
    else:
        print("board's version unknown (run the companion for a minute, or pass --board-version)")
    print(out.message)
    if out.kind == "available":
        print("not installed: the companion offers it to the board, and the board asks you first"
              if cfg.updates.firmware else "not installed: [updates] firmware = false, so the companion won't offer it")
    return 1 if out.kind == "failed" else 0
