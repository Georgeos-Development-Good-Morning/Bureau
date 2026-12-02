"""GitHub Releases, one way: what the firmware update (updates.py) and the companion's own
update (selfupdate.py) both do before they diverge.

`latest()` asks for a repository's recent releases and picks the newest one that carries the
wanted file; `download()` fetches that file with every guard; `parse_version()` / `is_newer()`
are the one rule for "is this newer". What stays with the callers: the firmware's ESP image check
and conversation with the board; the companion's running the installer.

The rules, in one place:

- Which release. Firmware and companion releases share one repository, so GitHub's single
  "latest release" is whichever was published last. Each updater instead reads the newest
  `PER_PAGE` releases and takes the highest version among those that are published (not a draft,
  not a pre-release) and carry its file.
- Hosts. The first request goes to github.com or api.github.com over https. A redirect may also
  go to `*.githubusercontent.com` (GitHub's file hosts change names), still https only.
- The token (a parameter; this module never looks one up) is sent to api.github.com only. With a
  token a file is read through the API (`Accept: application/octet-stream`), which is what works
  in a private repository; GitHub then redirects to its file host and the redirect guard drops
  the token. Without one, the public download link.
- Size: a reply is capped; a download is capped at the published size (+4 KB) when there is one,
  and must come to exactly that size.
- SHA-256: from the asset's `digest`, else from `<asset>.sha256` next to it, else from the release
  notes. When one is known the file must match it. (`sha_from` says which lines count.)
- Versions: `v1.2.3`, `V1.2`, `1.2.3-rc1`, `1.2.3+build` all read. A `-suffix` marks a
  pre-release: it sorts below the same number without it (1.2.3-rc1 < 1.2.3) and equal pre-releases
  of one number are not newer than each other, so a pre-release never looks newer than its own
  release. Anything else is unreadable, and an unreadable version is never newer.
- The system's proxy is honoured (an internet download, unlike the board).
"""

from __future__ import annotations

import hashlib
import http.client
import json
import re
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass, replace
from typing import Any, Callable

from .protocol import printable
from .providers.common.net import (
    USER_AGENT, _DeadlineHTTPHandler, _DeadlineHTTPSHandler, _SocketDeadline, _remaining, read_http_chunk,
)

API = "https://api.github.com"
API_HOST = "api.github.com"
START_HOSTS = ("github.com", API_HOST)
FILE_HOST_SUFFIX = ".githubusercontent.com"     # only ever reached by a redirect
MAX_API_BYTES = 2**20
MAX_LIST_BYTES = 4 * 2**20                      # PER_PAGE releases, notes and asset lists included
PER_PAGE = 30
MAX_SMALL_BYTES = 4096                          # a checksum file
SLACK_BYTES = 4096                              # what the published size may be exceeded by in transit
REPO_RE = re.compile(r"[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}")
HEX64 = re.compile(r"[0-9a-fA-F]{64}")


class ReleaseError(RuntimeError):
    """GitHub's answer, or a file from it, can't be used (the text says why)."""


class NoRelease(ReleaseError):
    """The repository has no release yet, or none with the wanted file."""


@dataclass(frozen=True)
class Release:
    tag: str
    version: str                    # the tag without its v
    name: str                       # the wanted file
    url: str                        # its public download address
    size: int = 0                   # 0 when GitHub gave none
    sha256: str | None = None       # lower case hex; None when the release gives none
    api_url: str = ""               # the file through the API: what a token can read in a private repository
    page: str = ""                  # the release's web page


# ---- versions ---------------------------------------------------------------------------------

_VERSION = re.compile(r"[vV]?(\d{1,6})\.(\d{1,6})(?:\.(\d{1,6}))?(-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.+_-]*)?")


def parse_version(text: str | None) -> tuple[int, int, int, int] | None:
    """(major, minor, patch, 1) for a release, (..., 0) for a pre-release (`-rc1`), None when it
    isn't numbers and dots. `1.2` is 1.2.0. Tuples compare as versions do."""
    m = _VERSION.fullmatch((text or "").strip())
    if not m:
        return None
    return int(m[1]), int(m[2]), int(m[3] or 0), 0 if m[4] else 1


def is_newer(candidate: str | None, current: str | None) -> bool:
    """Strictly newer. An unreadable version is never newer (nothing is offered on a guess)."""
    a, b = parse_version(candidate), parse_version(current)
    return a is not None and b is not None and a > b


# ---- fetching ---------------------------------------------------------------------------------

def _hostname(url: str) -> tuple[str, str]:
    try:
        parts = urllib.parse.urlsplit(url)
        return parts.scheme, (parts.hostname or "").lower()
    except ValueError:
        return "", ""


def allowed_start(url: str) -> bool:
    scheme, host = _hostname(url)
    return scheme == "https" and host in START_HOSTS


def allowed_redirect(url: str) -> bool:
    scheme, host = _hostname(url)
    return scheme == "https" and (host in START_HOSTS or host.endswith(FILE_HOST_SUFFIX))


class _Guard(urllib.request.HTTPRedirectHandler):
    """Redirects only to https on GitHub's own hosts, and never carries the token to another host."""

    max_redirections = 5

    def __init__(self, deadline: float | None = None) -> None:
        self.deadline = deadline

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if self.deadline is not None:
            left = _remaining(self.deadline)
            req.timeout = left
        if not allowed_redirect(newurl):
            raise urllib.error.URLError(f"redirected to a host that isn't GitHub's ({_hostname(newurl)[1]})")
        new = super().redirect_request(req, fp, code, msg, headers, newurl)
        if new is not None:
            if self.deadline is not None:
                new.timeout = _remaining(self.deadline)
            if _hostname(newurl)[1] != _hostname(req.full_url)[1]:
                new.headers.pop("Authorization", None)
                new.unredirected_hdrs.pop("Authorization", None)
        return new


# Uses the system's proxy settings (the default handlers), unlike the LAN calls to the board.
_DEFAULT_OPENER = urllib.request.build_opener(_Guard())
_opener = _DEFAULT_OPENER

Get = Callable[..., bytes]


def http_get(url: str, headers: dict[str, str] | None = None, max_bytes: int = MAX_API_BYTES,
             timeout: float = 30) -> bytes:
    """A GET to GitHub: https only, GitHub's hosts only, size capped, TLS verified, and bounded by
    one monotonic deadline across redirects, headers, and body reads. The token, if `headers`
    carries one, only goes to api.github.com."""
    if not allowed_start(url):
        raise ReleaseError(f"refusing to fetch {_hostname(url)[1] or 'that address'}: not GitHub")
    headers = dict(headers or {})
    if _hostname(url)[1] != API_HOST:
        headers.pop("Authorization", None)
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT, **headers})
    deadline = time.monotonic() + timeout
    timer: threading.Timer | None = None
    if _opener is _DEFAULT_OPENER:
        sockets = _SocketDeadline(deadline)
        opener = urllib.request.build_opener(_Guard(deadline), _DeadlineHTTPHandler(sockets),
                                             _DeadlineHTTPSHandler(sockets))
        timer = threading.Timer(_remaining(deadline), sockets.expire)
        timer.daemon = True
        timer.start()
    else:
        opener = _opener
    try:
        with opener.open(req, timeout=_remaining(deadline)) as resp:
            _remaining(deadline)
            buf = bytearray()
            while len(buf) <= max_bytes:
                chunk = read_http_chunk(resp, min(65536, max_bytes + 1 - len(buf)), deadline)
                if not chunk:
                    break
                buf += chunk
            body = bytes(buf)
            # A bounded read can return a short body without raising IncompleteRead.
            if getattr(resp, "length", None) not in (None, 0) and len(body) <= max_bytes:
                raise ReleaseError("GitHub sent an incomplete response")
    except urllib.error.HTTPError:
        raise
    except TimeoutError:
        raise ReleaseError("GitHub timed out") from None
    except http.client.HTTPException:
        if time.monotonic() >= deadline:
            raise ReleaseError("GitHub timed out") from None
        raise ReleaseError("GitHub sent an incomplete or invalid HTTP response") from None
    except OSError:
        if time.monotonic() >= deadline:
            raise ReleaseError("GitHub timed out") from None
        raise
    finally:
        if timer is not None:
            timer.cancel()
    if len(body) > max_bytes:
        raise ReleaseError(f"reply is over {max_bytes // 1024} KB")
    return body


def _file_get(get: Get, public_url: str, api_url: str, token: str, **kw: Any) -> bytes:
    if token and api_url:
        return get(api_url, headers={"Accept": "application/octet-stream",
                                     "Authorization": f"Bearer {token}"}, **kw)
    return get(public_url, **kw)


def sha_from(text: str, name: str, *, sole: bool = False) -> str | None:
    """A SHA-256 out of a checksum file or release notes. A line counts when it has a 64-digit hex
    and names the file (`<hex>  bureau.bin`, `bureau.bin: <hex>`). With `sole` (the text can only
    be about this file: its own `.sha256`, or the notes of a one-file release) a line that is just
    the hex, or `sha256: <hex>`, counts too."""
    hashes = set()
    for line in text.splitlines():
        if re.search(r"(?<![\w.-])\*?" + re.escape(name) + r"(?![\w.-])", line, re.I):
            hashes.update(h.lower() for h in re.findall(r"(?<![0-9a-f])[0-9a-f]{64}(?![0-9a-f])",
                                                       line, re.I))
        elif sole and (m := re.fullmatch(r"(?:sha-?256\s*[:=]\s*)?([0-9a-f]{64})", line.strip(), re.I)):
            hashes.add(m[1].lower())
    if len(hashes) > 1:
        raise ReleaseError("conflicting release checksums")
    return next(iter(hashes), None)


def _sidecar_sha(text: str, name: str) -> str:
    """Parse GNU, BSD, and bare SHA-256 checksum files."""
    file = re.escape(name)
    digest = r"([0-9a-f]{64})"
    formats = (rf"{digest}\s+\*?{file}", rf"sha-?256\s*\({file}\)\s*=\s*{digest}",
               rf"{file}\s*:\s*{digest}", rf"(?:sha-?256\s*[:=]\s*)?{digest}")
    pattern = re.compile("|".join(formats), re.IGNORECASE)
    hashes = set()
    for line in text.splitlines():
        if match := pattern.fullmatch(line.strip()):
            hashes.update(group.lower() for group in match.groups() if group is not None)
    if not hashes:
        raise ReleaseError("release checksum file has no valid SHA-256 for this asset")
    if len(hashes) > 1:
        raise ReleaseError("conflicting release checksums")
    return hashes.pop()


def _api_asset(asset: dict) -> str:
    """The asset's API address (`url`), only on api.github.com."""
    u = asset.get("url")
    return u if isinstance(u, str) and _hostname(u) == ("https", API_HOST) else ""


def parse_release(obj: Any, pick_asset: Callable[[str], bool],
                  want: str = "a file") -> tuple[Release, list[tuple[str, str]]]:
    """The release and any checksum assets still to be fetched."""
    if not isinstance(obj, dict):
        raise ReleaseError("GitHub's answer wasn't a release")
    tag = obj.get("tag_name")
    if not isinstance(tag, str) or parse_version(tag) is None:
        raise ReleaseError(f"release tag {printable(tag, 40)!r} isn't a version (v1.2.3)")
    if obj.get("draft") or obj.get("prerelease"):
        raise NoRelease(f"release {printable(tag, 40)} is a draft or pre-release")
    assets = [a for a in obj.get("assets") or [] if isinstance(a, dict)]
    asset = next((a for a in assets if pick_asset(str(a.get("name", "")))), None)
    if asset is None:
        raise NoRelease(f"release {printable(tag, 40)} has no {want} attached")
    name = str(asset["name"])
    url = asset.get("browser_download_url")
    if not isinstance(url, str) or not allowed_start(url):
        raise ReleaseError(f"release {printable(tag, 40)}'s {printable(name, 60)} isn't on GitHub")
    size = asset.get("size")
    size = size if isinstance(size, int) and not isinstance(size, bool) and size > 0 else 0
    sha = None
    digest = asset.get("digest")
    if digest is not None and digest != "":
        if not (isinstance(digest, str) and digest.lower().startswith("sha256:")
                and HEX64.fullmatch(digest[7:])):
            raise ReleaseError("invalid release asset digest")
        sha = digest[7:].lower()
    sidecars: list[tuple[str, str]] = []
    if sha is None:
        stem = name.rsplit(".", 1)[0]
        wanted = {f"{name}.sha256".lower(), f"{stem}.sha256".lower()}
        for a in assets:
            if str(a.get("name", "")).lower() in wanted:
                u = a.get("browser_download_url")
                if not isinstance(u, str) or not allowed_start(u):
                    raise ReleaseError("release checksum file isn't on GitHub")
                sidecars.append((u, _api_asset(a)))
    if sha is None and not sidecars and isinstance(obj.get("body"), str):
        others = [a for a in assets if a is not asset and not str(a.get("name", "")).lower().endswith(".sha256")]
        sha = sha_from(obj["body"], name, sole=not others)
    rel = Release(tag=tag, version=tag.lstrip("vV"), name=name, url=url, size=size, sha256=sha,
                  api_url=_api_asset(asset), page=str(obj.get("html_url") or ""))
    return rel, sidecars


def _pick(listing: Any, pick_asset: Callable[[str], bool], want: str) -> dict:
    """The newest published release in `listing` with a file `pick_asset` says yes to: highest
    version first, the list's own order (newest first) between equal ones. Drafts and pre-releases
    are passed over. Raises NoRelease / ReleaseError. No network."""
    if not isinstance(listing, list):
        raise ReleaseError("GitHub's answer wasn't a list of releases")
    if not listing:
        raise NoRelease("no releases yet")
    best: tuple[tuple[int, int, int, int], dict] | None = None
    unreadable: list[Any] = []                  # tags of releases with the file that aren't versions
    for obj in listing:
        if not isinstance(obj, dict) or obj.get("draft") or obj.get("prerelease"):
            continue
        if not any(isinstance(a, dict) and pick_asset(str(a.get("name", ""))) for a in obj.get("assets") or []):
            continue
        tag = obj.get("tag_name")
        key = parse_version(tag) if isinstance(tag, str) else None
        if key is None:
            unreadable.append(tag)
            continue
        if best is None or key > best[0]:
            best = (key, obj)
    if best is not None:
        return best[1]
    if unreadable:
        raise ReleaseError(f"release tag {printable(unreadable[0], 40)!r} isn't a version (v1.2.3)")
    raise NoRelease(f"no published release has {want} attached")


def latest(repo: str, token: str, pick_asset: Callable[[str], bool], get: Get = http_get,
           want: str = "a file") -> Release:
    """The newest published release with the one file `pick_asset(name)` says yes to (the first
    such in it; `want` names it in messages), out of the repository's newest `PER_PAGE` releases.
    NoRelease when there is none; ReleaseError / OSError when GitHub can't be asked or its answer
    can't be used. Blocking."""
    if not REPO_RE.fullmatch(repo or ""):
        raise ReleaseError(f"[updates] repo must be owner/name, not {printable(repo, 60)!r}")
    headers = {"Accept": "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    try:
        body = get(f"{API}/repos/{repo}/releases?per_page={PER_PAGE}", headers=headers,
                   max_bytes=MAX_LIST_BYTES)
    except urllib.error.HTTPError as e:
        if e.code == 404:
            raise NoRelease("no releases yet") from None
        raise ReleaseError(f"GitHub answered {e.code}") from None
    try:
        listing = json.loads(body)
    except (ValueError, RecursionError):
        raise ReleaseError("GitHub's answer wasn't JSON") from None
    rel, sidecars = parse_release(_pick(listing, pick_asset, want), pick_asset, want)
    for sha_url, sha_api_url in sidecars:
        try:
            body = _file_get(get, sha_url, sha_api_url, token, max_bytes=MAX_SMALL_BYTES)
            if len(body) > MAX_SMALL_BYTES:
                raise ReleaseError("release checksum file is too large")
            sha = _sidecar_sha(body.decode("utf-8-sig"), rel.name)
        except (OSError, UnicodeError, http.client.HTTPException):
            raise ReleaseError("couldn't read the release checksum file") from None
        if rel.sha256 and sha != rel.sha256:
            raise ReleaseError("conflicting release checksums")
        rel = replace(rel, sha256=sha)
    return rel


def download(rel: Release, token: str, max_bytes: int, get: Get = http_get, timeout: float = 120) -> bytes:
    """The release's file, checked: size cap (`max_bytes`, or the published size when smaller),
    the published size exactly, and its SHA-256 when one is known."""
    cap = min(max_bytes, rel.size + SLACK_BYTES) if rel.size else max_bytes
    data = _file_get(get, rel.url, rel.api_url, token, max_bytes=cap, timeout=timeout)
    if len(data) > cap:
        raise ReleaseError(f"{rel.name} exceeds the download limit")
    if rel.size and len(data) != rel.size:
        raise ReleaseError(f"{rel.name} came to {len(data)} bytes, GitHub says {rel.size}")
    if rel.sha256 and hashlib.sha256(data).hexdigest() != rel.sha256:
        raise ReleaseError(f"{rel.name} doesn't match the release's SHA-256: not installed")
    return data
