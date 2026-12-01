"""Companion self-update from GitHub Releases: ask first, never silent.

`check()` asks the Releases API for the latest release and returns an `Offer` only when it
is strictly newer than this install and not skipped. Nothing is downloaded or run until
`install()` is called, which the tray (or `bureau self-update`) does only after the person
said yes. Only the installed Windows build updates itself; a uv/git install is told how to.

Network and process calls are injected (`fetch`, `download`, `popen`), so tests never touch
the network or start a program. Standard library only.
"""

from __future__ import annotations

import hashlib
import json
import logging
import os
import random
import re
import subprocess
import sys
import tempfile
import tomllib
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

from . import __version__
from .config import RELEASES_REPO
from .paths import config_dir

log = logging.getLogger(__name__)

# Where releases come from: config.RELEASES_REPO, shared with the firmware updater, so a
# repository move is one edit.
# `[updates] repo = "owner/name"` in config.toml overrides it for both. urllib follows
# GitHub's 301 redirects when a repository moves.
DEFAULT_REPO = RELEASES_REPO
REPO_RE = re.compile(r"[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}")


def api_url(repo: str = DEFAULT_REPO) -> str:
    return f"https://api.github.com/repos/{repo}/releases/latest"


DEFAULT_INTERVAL_H = 6.0
MAX_BYTES = 300 * 1024 * 1024          # the installer is ~40 MB; refuse anything absurd
ASSET_RE = re.compile(r"^Bureau-Setup-.+\.exe$", re.IGNORECASE)
# Where a release asset may be downloaded from: GitHub only, over TLS.
ALLOWED_HOSTS = ("github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com")
STATE_NAME = "update-state.json"
UPDATE_HINT = "update with `git pull && uv sync` in your Bureau checkout"


class UpdateError(RuntimeError):
    pass


@dataclass
class Offer:
    version: str
    asset_name: str
    asset_url: str
    sha256: str | None
    page: str = ""
    api_url: str = ""       # the installer through the API: what a token can read in a private repository


@dataclass
class Settings:
    companion: bool
    interval_h: float
    repo: str = DEFAULT_REPO


def settings(path: Path | None = None) -> Settings:
    """[updates] companion / interval_h from config.toml. Off by default except in the installed build."""
    raw: dict = {}
    path = path or config_dir() / "config.toml"
    try:
        with path.open("rb") as f:
            raw = tomllib.load(f).get("updates", {})
    except (OSError, tomllib.TOMLDecodeError):
        raw = {}
    if not isinstance(raw, dict):
        raw = {}
    on = raw.get("companion")
    interval = raw.get("interval_h")
    repo = raw.get("repo")
    return Settings(
        repo=repo if isinstance(repo, str) and REPO_RE.fullmatch(repo) else DEFAULT_REPO,
        companion=on if isinstance(on, bool) else bool(getattr(sys, "frozen", False)),
        interval_h=float(interval) if isinstance(interval, (int, float)) and not isinstance(interval, bool)
        and 1 <= interval <= 24 * 30 else DEFAULT_INTERVAL_H,
    )


# ---- versions and state ---------------------------------------------------------------------
def parse_version(text: str) -> tuple[int, ...] | None:
    m = re.fullmatch(r"v?(\d{1,6})\.(\d{1,6})(?:\.(\d{1,6}))?", text.strip())
    return tuple(int(g or 0) for g in m.groups()) if m else None


def is_newer(candidate: str, current: str = __version__) -> bool:
    a, b = parse_version(candidate), parse_version(current)
    return a is not None and b is not None and a > b


def _state_path() -> Path:
    return config_dir() / STATE_NAME


def load_state(path: Path | None = None) -> dict:
    try:
        data = json.loads((path or _state_path()).read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else {}
    except (OSError, ValueError):
        return {}


def skip_version(version: str, path: Path | None = None) -> None:
    path = path or _state_path()
    state = load_state(path)
    state["skipped"] = version
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(state), encoding="utf-8")


# ---- asking GitHub --------------------------------------------------------------------------
def _github_token() -> str:
    """The GitHub token from `bureau set-github-token` (or $BUREAU_GITHUB_TOKEN), if any: it lets
    the check read releases of a private repository. Never logged."""
    try:
        from .config import get_github_token
        return get_github_token()
    except Exception:
        return ""


def _auth(url: str) -> dict[str, str]:
    """The token goes to api.github.com only; the redirect guard drops it on the way to a file host."""
    token = _github_token() if urllib.parse.urlsplit(url).hostname == "api.github.com" else ""
    return {"Authorization": f"Bearer {token}"} if token else {}


def _http_get(url: str, limit: int = 1024 * 1024) -> bytes:
    # System proxy allowed (this is an internet download, unlike the board); TLS verified.
    from .updates import _opener   # GitHub hosts only, and the token never follows a redirect elsewhere
    req = urllib.request.Request(url, headers={"Accept": "application/vnd.github+json",
                                               "User-Agent": f"bureau-companion/{__version__}", **_auth(url)})
    with _opener.open(req, timeout=20) as r:
        data = r.read(limit + 1)
    if len(data) > limit:
        raise UpdateError("response too large")
    return data


def _sha_for(release: dict, asset: dict) -> str | None:
    digest = asset.get("digest")
    if isinstance(digest, str) and re.fullmatch(r"sha256:[0-9a-fA-F]{64}", digest):
        return digest[7:].lower()
    name = asset.get("name", "")
    body = release.get("body") if isinstance(release.get("body"), str) else ""
    m = re.search(r"\b([0-9a-fA-F]{64})\b\s+\*?" + re.escape(name), body)
    return m.group(1).lower() if m else None


def latest(fetch: Callable[[str], bytes] = _http_get, repo: str = DEFAULT_REPO) -> Offer | None:
    """The newest published installer, or None (no release yet, or none with an installer)."""
    try:
        release = json.loads(fetch(api_url(repo)))
    except urllib.error.HTTPError as e:
        if e.code == 404:
            return None
        raise UpdateError(f"GitHub answered {e.code}") from None
    except (OSError, ValueError) as e:
        raise UpdateError(f"couldn't reach GitHub ({type(e).__name__})") from None
    if not isinstance(release, dict) or release.get("draft") or release.get("prerelease"):
        return None
    tag = release.get("tag_name")
    if not isinstance(tag, str) or parse_version(tag) is None:
        return None
    for asset in release.get("assets") or []:
        if isinstance(asset, dict) and ASSET_RE.match(str(asset.get("name", ""))) \
                and isinstance(asset.get("browser_download_url"), str):
            api = asset.get("url")
            api = api if isinstance(api, str) and api.startswith("https://api.github.com/") else ""
            return Offer(tag.lstrip("v"), asset["name"], asset["browser_download_url"],
                         _sha_for(release, asset), str(release.get("html_url", "")), api)
    return None


def check(fetch: Callable[[str], bytes] = _http_get, current: str = __version__,
          state: dict | None = None, repo: str | None = None) -> Offer | None:
    """An Offer when a strictly newer, not skipped release exists. Downloads nothing."""
    offer = latest(fetch, repo or settings().repo)
    if offer is None or not is_newer(offer.version, current):
        return None
    if (state if state is not None else load_state()).get("skipped") == offer.version:
        return None
    return offer


# ---- installing (only after a yes) ----------------------------------------------------------
def can_self_update() -> bool:
    return sys.platform == "win32" and bool(getattr(sys, "frozen", False))


def _download(url: str, dest: Path) -> None:
    from .updates import _opener   # GitHub hosts only, and the token never follows a redirect elsewhere
    parts = urllib.parse.urlsplit(url)
    if parts.scheme != "https" or (parts.hostname or "") not in (*ALLOWED_HOSTS, "api.github.com"):
        raise UpdateError("the download is not on GitHub")
    headers = {"User-Agent": f"bureau-companion/{__version__}", **_auth(url)}
    if parts.hostname == "api.github.com":
        headers["Accept"] = "application/octet-stream"   # the asset itself, not its description
    req = urllib.request.Request(url, headers=headers)
    got = 0
    with _opener.open(req, timeout=60) as r, dest.open("wb") as out:
        while chunk := r.read(1 << 16):
            got += len(chunk)
            if got > MAX_BYTES:
                raise UpdateError("the download is too large")
            out.write(chunk)


def sha256_of(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()


def installer_command(path: Path) -> list[str]:
    # /CLOSEAPPLICATIONS stops a running Bureau.exe; /UPDATE=1 makes the installer start the tray again.
    return [str(path), "/SILENT", "/CLOSEAPPLICATIONS", "/NORESTART", "/UPDATE=1"]


def install(offer: Offer, download: Callable[[str, Path], None] = _download,
            popen: Callable[..., object] = subprocess.Popen, tmp_dir: Path | None = None) -> Path:
    """Download, verify, launch the installer. Call only after the person confirmed."""
    if not can_self_update():
        raise UpdateError(UPDATE_HINT)
    folder = Path(tempfile.mkdtemp(prefix="bureau-update-", dir=tmp_dir))
    dest = folder / offer.asset_name        # asset_name already matched ASSET_RE: no path parts
    if Path(offer.asset_name).name != offer.asset_name:
        raise UpdateError("bad asset name")
    # Through the API when a token is set (works for a private repository), else the public link.
    download(offer.api_url if offer.api_url and _github_token() else offer.asset_url, dest)
    if offer.sha256 and sha256_of(dest) != offer.sha256:
        dest.unlink(missing_ok=True)
        raise UpdateError("the download's checksum doesn't match; not installing")
    popen(installer_command(dest), close_fds=True)   # argv list, never a shell
    return dest


def next_delay_s(interval_h: float, failures: int) -> float:
    """Seconds to the next check: the interval with +-10 % jitter, doubled per failure (max 24 h)."""
    base = min(interval_h * 3600 * (2 ** failures), 24 * 3600)
    return base * random.uniform(0.9, 1.1)


def describe(offer: Offer) -> str:
    return (f"Bureau {offer.version} is available (you have {__version__}).\n\n"
            + ("" if offer.sha256 else "No checksum is published for this release.\n\n")
            + "Download and install it now? Bureau will close and start again.")


def main(check_only: bool = False, out=print, ask: Callable[[str], bool] | None = None,
         fetch: Callable[[str], bytes] = _http_get) -> int:
    """`bureau self-update [--check]`."""
    try:
        offer = check(fetch)
    except UpdateError as e:
        out(f"update check failed: {e}")
        return 1
    if offer is None:
        out(f"Bureau {__version__} is up to date (or no release is published yet).")
        return 0
    out(f"Bureau {offer.version} is available (you have {__version__}): {offer.page}")
    if check_only:
        return 0
    if not can_self_update():
        out(UPDATE_HINT)
        return 0
    yes = ask if ask is not None else (lambda q: input(q + " [y/N] ").strip().lower() in ("y", "yes"))
    if not yes("Download and install it now?"):
        return 0
    try:
        install(offer)
    except UpdateError as e:
        out(f"update failed: {e}")
        return 1
    out("the installer is running; Bureau restarts when it is done")
    return 0
