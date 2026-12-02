"""Companion self-update from GitHub Releases: ask first, never silent.

`check()` asks the Releases API for the newest release that carries the installer (firmware
releases in the same repository are passed over) and returns an `Offer` only when it
is strictly newer than this install and not skipped. Nothing is downloaded or run until
`install()` is called, which the tray (or `bureau self-update`) does only after the person
said yes. Only the installed Windows build updates itself; a uv/git install is told how to.

Asking GitHub, the guards on a download, the checksum and the version rule are releases.py's,
shared with the firmware update; what is left here is the installer: which release file it is,
the skipped version, and running it. The `[updates]` settings (repo, interval_h, companion) are
the ones config.py already validated. `[updates] repo = "owner/name"` points both updaters
elsewhere; a bad value is an error, not a silent default.

Network and process calls are injected (`get`, `download`, `popen`), so tests never touch
the network or start a program.
"""

from __future__ import annotations

import json
import logging
import random
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Callable

from . import __version__, releases
from .config import ConfigError, UpdatesConfig
from .paths import config_dir

log = logging.getLogger(__name__)

MAX_BYTES = 300 * 1024 * 1024          # the installer is ~40 MB; refuse anything absurd
ASSET_RE = re.compile(r"^Bureau-Setup-.+\.exe$", re.IGNORECASE)
STATE_NAME = "update-state.json"
UPDATE_HINT = "update with `git pull && uv sync` in your Bureau checkout"


UpdateError = releases.ReleaseError
Offer = releases.Release        # the installer found in the newest release that has one


def settings(updates: UpdatesConfig | None = None) -> UpdatesConfig:
    """`[updates]` from config.toml, as config.py validated it (the one place these are read).
    A config that can't be read gives the defaults: the check still works, the file is reported
    elsewhere (the companion refuses to start on it)."""
    if updates is not None:
        return updates
    from . import config
    try:
        return config.load().updates
    except ConfigError as e:
        log.warning("self-update uses the default [updates] settings: %s", e)
        return UpdatesConfig(companion=bool(getattr(sys, "frozen", False)))


# ---- state ---------------------------------------------------------------------------------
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
        from .config import get_secret
        return get_secret("github")
    except Exception:
        return ""


def _is_installer(name: str) -> bool:
    return bool(ASSET_RE.match(name))


def check(get: releases.Get = releases.http_get, current: str = __version__,
          state: dict | None = None, repo: str | None = None) -> Offer | None:
    """An Offer when a strictly newer, not skipped release exists. Downloads nothing. None when
    there is nothing to offer (no release, no installer in it); UpdateError when GitHub can't be
    asked or its answer can't be used (including an `[updates] repo` that isn't owner/name)."""
    try:
        offer = releases.latest(repo or settings().repo, _github_token(), _is_installer, get,
                                want="installer")
    except releases.NoRelease:
        return None
    except OSError as e:
        raise UpdateError(f"couldn't reach GitHub ({type(e).__name__})") from None
    if not releases.is_newer(offer.version, current):
        return None
    if (state if state is not None else load_state()).get("skipped") == offer.version:
        return None
    return offer


# ---- installing (only after a yes) ----------------------------------------------------------
def can_self_update() -> bool:
    return sys.platform == "win32" and bool(getattr(sys, "frozen", False))


def installer_command(path: Path) -> list[str]:
    # /CLOSEAPPLICATIONS stops a running Bureau.exe; /UPDATE=1 makes the installer start the tray again.
    return [str(path), "/SILENT", "/CLOSEAPPLICATIONS", "/NORESTART", "/UPDATE=1"]


def _download(offer: Offer) -> bytes:
    return releases.download(offer, _github_token(), MAX_BYTES)


def install(offer: Offer, download: Callable[[Offer], bytes] = _download,
            popen: Callable[..., object] = subprocess.Popen, tmp_dir: Path | None = None) -> Path:
    """Download (releases.download checks size and SHA-256), launch the installer. Call only after
    the person confirmed."""
    if not can_self_update():
        raise UpdateError(UPDATE_HINT)
    if Path(offer.name).name != offer.name:         # already matched ASSET_RE: no path parts
        raise UpdateError("bad asset name")
    data = download(offer)
    dest = Path(tempfile.mkdtemp(prefix="bureau-update-", dir=tmp_dir)) / offer.name
    dest.write_bytes(data)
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
         get: releases.Get = releases.http_get) -> int:
    """`bureau self-update [--check]`."""
    try:
        offer = check(get)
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
