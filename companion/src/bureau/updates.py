"""Firmware updates found on GitHub Releases: `bureau check-update`, and the offer the companion
makes to the board a few times a day.

What this does and never does:

- It looks at the repository's latest release (`RELEASES_REPO`, or `[updates] repo` in config.toml)
  and offers only a version strictly newer than the board's. Never a downgrade, never the same.
- It never installs by itself. The offer is the board's own "Update available ... Install now?"
  question (ota.ask_board, `X-Bureau-Source: github`); only after someone taps Install on the
  board is the image downloaded, and then sent through the usual update path. Not now is
  remembered per version (updates-state.json next to config.toml), so the board isn't nagged.
- The image comes from github.com (or the hosts it redirects to) over TLS that is verified, capped
  in size, and checked against a SHA-256 when the release publishes one. The system's proxy is
  honoured for this internet download; the board itself is always reached directly (ota.py).
- A board running signed-update firmware only takes images signed with its own key. Release
  images are signed with the repository's key ("Draft release" workflow); one signed with
  another key, or an older unsigned release, is refused: that is reported, once per version.
"""

from __future__ import annotations

import asyncio
import hashlib
import json
import logging
import os
import random
import re
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass, replace
from pathlib import Path
from typing import Any, Callable

from . import ota
from .config import RELEASES_REPO  # re-exported: updates.RELEASES_REPO
from .paths import config_dir
from .protocol import printable
from .providers.common.net import USER_AGENT, Backoff

log = logging.getLogger(__name__)

API = "https://api.github.com"
ASSET_NAME = "bureau.bin"
STATE_FILE = "updates-state.json"
MAX_IMAGE_BYTES = 7 * 2**20        # a firmware slot (partitions.csv)
MAX_API_BYTES = 2**20
MAX_SMALL_BYTES = 4096             # a checksum file
HOSTS_API = ("api.github.com",)
RETRY_S, RETRY_CAP_S = 300.0, 3600.0
FIRST_CHECK_S = (30.0, 90.0)       # after connecting: let the board settle, and spread many companions out
JITTER = 0.1
REPO_RE = re.compile(r"^[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}$")
HEX64 = re.compile(r"^[0-9a-fA-F]{64}$")


class NoRelease(Exception):
    """The repository has no release yet, or none with firmware attached."""


class UpdateError(Exception):
    pass


# ---- versions ---------------------------------------------------------------------------------

def parse_version(text: str | None) -> tuple[int, int, int] | None:
    """`v1.2.3`, `1.2.3`, `1.2` (the third part 0). None when it isn't numbers and dots."""
    m = re.fullmatch(r"[vV]?(\d{1,5})\.(\d{1,5})(?:\.(\d{1,5}))?(?:[-+][0-9A-Za-z.+_-]*)?", (text or "").strip())
    if not m:
        return None
    return int(m[1]), int(m[2]), int(m[3] or 0)


def is_newer(candidate: str | None, current: str | None) -> bool:
    """Strictly newer. An unreadable version is never newer (nothing is offered on a guess)."""
    a, b = parse_version(candidate), parse_version(current)
    return a is not None and b is not None and a > b


# ---- GitHub -----------------------------------------------------------------------------------

@dataclass(frozen=True)
class Release:
    tag: str
    version: str                    # the tag without its v
    asset_url: str
    size: int
    sha256: str | None = None       # lower case hex; None when the release gives none
    sha_url: str | None = None      # a checksum file to read it from, when it isn't in the API reply
    api_url: str = ""               # the asset through the API: what a token can read in a private repository
    sha_api_url: str = ""           # the same for the checksum file


def _allowed_host(url: str) -> bool:
    parts = urllib.parse.urlsplit(url)
    host = (parts.hostname or "").lower()
    return parts.scheme == "https" and (host in ("github.com", *HOSTS_API) or host.endswith(".githubusercontent.com"))


class _Guard(urllib.request.HTTPRedirectHandler):
    """Redirects only to https on GitHub's own hosts, and never carries the token to another host."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not _allowed_host(newurl):
            raise urllib.error.URLError(f"redirected to a host that isn't GitHub's ({urllib.parse.urlsplit(newurl).hostname})")
        new = super().redirect_request(req, fp, code, msg, headers, newurl)
        if new is not None and urllib.parse.urlsplit(newurl).hostname != urllib.parse.urlsplit(req.full_url).hostname:
            new.headers.pop("Authorization", None)
            new.unredirected_hdrs.pop("Authorization", None)
        return new


# Uses the system's proxy settings (the default handlers), unlike the LAN calls to the board.
_opener = urllib.request.build_opener(_Guard())


def http_get(url: str, headers: dict[str, str] | None = None, max_bytes: int = MAX_API_BYTES,
             timeout: float = 30) -> bytes:
    """A GET to GitHub: https only, GitHub's hosts only, size capped, TLS verified."""
    if not _allowed_host(url):
        raise UpdateError(f"refusing to fetch {urllib.parse.urlsplit(url).hostname or 'that address'}: not GitHub")
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT, **(headers or {})})
    with _opener.open(req, timeout=timeout) as resp:
        body = resp.read(max_bytes + 1)
    if len(body) > max_bytes:
        raise UpdateError(f"reply is over {max_bytes // 1024} KB")
    return body


Get = Callable[..., bytes]


def _sha_from(text: str, name: str = ASSET_NAME) -> str | None:
    """A SHA-256 out of a checksum file or a release body: `<hex>  bureau.bin`, `sha256: <hex>`, or just the hex."""
    for line in text.splitlines():
        m = re.search(r"\b([0-9a-fA-F]{64})\b", line)
        if m and (name in line or re.search(r"sha-?256", line, re.I) or line.strip() == m[1]):
            return m[1].lower()
    return None


def parse_release(obj: Any, repo: str = RELEASES_REPO) -> Release:
    if not isinstance(obj, dict):
        raise UpdateError("GitHub's answer wasn't a release")
    tag = obj.get("tag_name")
    if not isinstance(tag, str) or parse_version(tag) is None:
        raise UpdateError(f"the latest release's tag {printable(tag, 40)!r} isn't a version (v1.2.3)")
    if obj.get("draft") or obj.get("prerelease"):
        raise NoRelease("the latest release is a draft or pre-release")
    assets = [a for a in obj.get("assets") or [] if isinstance(a, dict)]
    asset = next((a for a in assets if a.get("name") == ASSET_NAME), None)
    if asset is None:
        raise NoRelease(f"release {printable(tag, 40)} has no {ASSET_NAME} attached")
    url = asset.get("browser_download_url")
    if not isinstance(url, str) or not _allowed_host(url):
        raise UpdateError(f"release {printable(tag, 40)}'s {ASSET_NAME} isn't on GitHub")
    size = asset.get("size")
    size = size if isinstance(size, int) and not isinstance(size, bool) else 0
    sha = None
    digest = asset.get("digest")
    if isinstance(digest, str) and digest.lower().startswith("sha256:") and HEX64.match(digest[7:]):
        sha = digest[7:].lower()
    sha_url, sha_api_url = None, ""
    if sha is None:
        for a in assets:
            name = str(a.get("name", ""))
            u = a.get("browser_download_url")
            if name.lower().endswith(".sha256") and isinstance(u, str) and _allowed_host(u):
                sha_url, sha_api_url = u, _api_asset(a)
                break
    if sha is None and sha_url is None and isinstance(obj.get("body"), str):
        sha = _sha_from(obj["body"])
    return Release(tag=tag, version=tag.lstrip("vV"), asset_url=url, size=size, sha256=sha, sha_url=sha_url,
                   api_url=_api_asset(asset), sha_api_url=sha_api_url)


def _api_asset(asset: dict) -> str:
    """The asset's API address (`url`), only on api.github.com."""
    u = asset.get("url")
    return u if isinstance(u, str) and urllib.parse.urlsplit(u).hostname in HOSTS_API \
        and urllib.parse.urlsplit(u).scheme == "https" else ""


def _asset_get(get: Get, public_url: str, api_url: str, token: str, **kw: Any) -> bytes:
    """A release file. With a token, through the API (`Accept: application/octet-stream`), which is
    what works in a private repository; GitHub then redirects to its file host and the redirect
    guard leaves the token behind. Without one, the public download link."""
    if token and api_url:
        return get(api_url, headers={"Accept": "application/octet-stream",
                                     "Authorization": f"Bearer {token}"}, **kw)
    return get(public_url, **kw)


def fetch_latest(repo: str = RELEASES_REPO, token: str = "", get: Get = http_get) -> Release:
    """The latest release's firmware. NoRelease when there is none; UpdateError / OSError when
    GitHub can't be asked. Blocking."""
    if not REPO_RE.match(repo):
        raise UpdateError(f"[updates] repo must be owner/name, not {printable(repo, 60)!r}")
    headers = {"Accept": "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    try:
        body = get(f"{API}/repos/{repo}/releases/latest", headers=headers)
    except urllib.error.HTTPError as e:
        if e.code == 404:
            raise NoRelease("no releases yet") from None
        raise UpdateError(f"GitHub answered {e.code}") from None
    try:
        rel = parse_release(json.loads(body), repo)
    except ValueError:
        raise UpdateError("GitHub's answer wasn't JSON") from None
    if rel.sha256 is None and rel.sha_url:
        try:
            text = _asset_get(get, rel.sha_url, rel.sha_api_url, token, max_bytes=MAX_SMALL_BYTES)
            rel = replace(rel, sha256=_sha_from(text.decode(errors="replace")))
        except (OSError, UpdateError) as e:
            log.info("couldn't read the release's checksum file (%s)", printable(e, 80))
    return rel


def download(rel: Release, get: Get = http_get, token: str = "") -> bytes:
    """The release's image, checked: size cap, an ESP32 image, and its SHA-256 when one is published."""
    cap = min(MAX_IMAGE_BYTES, rel.size + 4096) if rel.size else MAX_IMAGE_BYTES
    image = _asset_get(get, rel.asset_url, rel.api_url, token, max_bytes=cap, timeout=120)
    if not image or image[0] != ota.ESP_IMAGE_MAGIC:
        raise UpdateError(f"{ASSET_NAME} in release {rel.tag} isn't ESP32 firmware")
    if rel.size and len(image) != rel.size:
        raise UpdateError(f"{ASSET_NAME} came to {len(image)} bytes, GitHub says {rel.size}")
    if rel.sha256 and hashlib.sha256(image).hexdigest() != rel.sha256:
        raise UpdateError(f"{ASSET_NAME} doesn't match the release's SHA-256: not installed")
    return image


# ---- what was declined --------------------------------------------------------------------------

class State:
    """updates-state.json next to config.toml: versions the owner said Not now to (or whose image
    the board refused), and when the board was last asked, so a restart doesn't ask again."""

    def __init__(self, path: Path | None = None, clock: Callable[[], float] = time.time) -> None:
        self.path = path or config_dir() / STATE_FILE
        self.clock = clock
        self.data: dict[str, Any] = {}
        try:
            data = json.loads(self.path.read_text(encoding="utf-8"))
            if isinstance(data, dict):
                self.data = data
        except (OSError, ValueError):
            pass

    def _save(self) -> None:
        try:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            tmp = self.path.with_suffix(".tmp")
            tmp.write_text(json.dumps(self.data, indent=2) + "\n", encoding="utf-8")
            os.replace(tmp, self.path)
        except OSError as e:
            log.warning("couldn't save %s: %s", self.path.name, e)

    def declined(self, tag: str) -> bool:
        return tag in self.data.get("declined", [])

    def decline(self, tag: str) -> None:
        self.data["declined"] = [*[t for t in self.data.get("declined", []) if t != tag], tag][-10:]
        self._save()

    def asked_recently(self, tag: str, within_s: float) -> bool:
        asked = self.data.get("asked", {})
        return asked.get("tag") == tag and 0 <= self.clock() - float(asked.get("at", 0)) < within_s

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
    def __init__(self, host: str, port: int, token: str, *, repo: str = RELEASES_REPO, github_token: str = "",
                 state: State | None = None, interval_h: float = 6.0, computer: str = "",
                 get: Get = http_get, opener=None, cert: str = "", tls_port: int = 443) -> None:
        self.host, self.port, self.token = host, port, token
        self.cert, self.tls_port = cert, tls_port   # the board's saved certificate: https (tls.py)
        self.repo, self.github_token = repo, github_token
        self.state = state or State()
        self.interval_s = max(1.0, interval_h) * 3600.0
        self.computer = computer
        self.get, self.opener = get, opener

    def find(self, board_version: str | None) -> Outcome:
        """Looks, and never touches the board. `available` when a strictly newer release exists."""
        try:
            rel = fetch_latest(self.repo, self.github_token, self.get)
        except NoRelease as e:
            return Outcome("none", str(e))
        except (UpdateError, OSError) as e:
            return Outcome("failed", f"couldn't check for firmware: {printable(getattr(e, 'reason', e), 160)}")
        if board_version is None or parse_version(board_version) is None:
            return Outcome("failed", f"the board's version is unknown, so nothing is offered (latest is {rel.tag})", rel)
        if not is_newer(rel.tag, board_version):
            return Outcome("current", f"the board runs {board_version}; the latest release is {rel.tag}", rel)
        if self.state.declined(rel.tag):
            return Outcome("declined", f"{rel.tag} is available; you said Not now to it", rel)
        return Outcome("available", f"{rel.tag} is available (the board runs {board_version})", rel)

    def offer(self, board_version: str | None) -> Outcome:
        """find(), then ask the board; download and install only after its Allow. Blocking."""
        found = self.find(board_version)
        if found.kind != "available" or found.release is None:
            return found
        rel = found.release
        if self.state.asked_recently(rel.tag, self.interval_s):
            return Outcome("offered-later", f"asked about {rel.tag} a little while ago; not again yet", rel)
        asked = ota.ask_board(self.host, self.port, self.token, version=rel.version, computer=self.computer,
                              cert=self.cert, tls_port=self.tls_port,
                              source="github", opener=self.opener)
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
        theirs = ota.image_version(image)
        if not is_newer(theirs, board_version):
            return Outcome("failed", f"the downloaded image says {theirs or 'no version'}, not newer than {board_version}: not sent", rel)
        if not ota.is_signed(image):
            log.info("the release image isn't signed: a board running signed-update firmware will refuse it")
        ok, message = ota.post_image(self.host, self.port, self.token, image, grant=asked.grant,
                                     cert=self.cert, tls_port=self.tls_port)
        if ok:
            return Outcome("installed", f"installed {rel.tag}; the board is restarting", rel)
        self.state.decline(rel.tag)   # the same image would be refused again
        if "signed" in message:
            message += (". A board running signed-update firmware only takes images signed with its own key, "
                        "and GitHub's release image isn't: sign and install it yourself (docs/SECURITY.md)")
        return Outcome("refused", message, rel)

    async def run(self, board_version: Callable[[], str | None], sleep=asyncio.sleep) -> None:
        """A session's background job: once soon after connecting, then every interval (a little
        jittered), sooner after a failure (Backoff). Returns only when cancelled."""
        backoff = Backoff(self.interval_s, RETRY_S, RETRY_CAP_S)
        await sleep(random.uniform(*FIRST_CHECK_S))
        while True:
            out = await asyncio.to_thread(self.offer, board_version())
            if out.kind == "failed":
                delay = backoff.failure()
                log.warning("firmware update: %s (trying again in %.0f min)", out.message, delay / 60)
            else:
                backoff.success()
                delay = self.interval_s
                level = (logging.WARNING if out.kind == "refused" else
                         logging.INFO if out.kind in ("installed", "denied", "unanswered", "available") else logging.DEBUG)
                log.log(level, "firmware update: %s", out.message)
            await sleep(delay * random.uniform(1 - JITTER, 1 + JITTER))


def check_update_main(cfg, board_version: str | None = None) -> int:
    """`bureau check-update`: prints what GitHub has and what the board runs; installs nothing and
    doesn't open a connection to the board (the running companion's last report has its version)."""
    from . import board_info

    source = "given"
    if not board_version:
        diag = board_info.read() or {}
        board_version = diag.get("firmware") if isinstance(diag.get("firmware"), str) else None
        source = "its last report to the companion"
    up = Updater(cfg.host, cfg.port, cfg.token, repo=cfg.updates.repo, github_token=cfg.github.token)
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
