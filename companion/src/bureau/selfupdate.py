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

import hashlib
import json
import logging
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Callable

from . import __version__, releases
from .config import ConfigError, UpdatesConfig
from .paths import atomic_write_bytes, atomic_write_text, config_dir

log = logging.getLogger(__name__)

MAX_BYTES = 300 * 1024 * 1024          # the installer is ~40 MB; refuse anything absurd
ASSET_RE = re.compile(r"^Bureau-Setup-.+\.exe$", re.IGNORECASE)
STATE_NAME = "update-state.json"
UPDATE_HINT = "update with `git pull && uv sync` in your Bureau checkout"
SIGNING_HINT = "automatic installation requires a pinned publisher signature; download it from the release page"
EXPECTED_PUBLISHER = ""   # an exact Authenticode signer subject, pinned by the distributor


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
    atomic_write_text(path, json.dumps(state))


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
    return bool(ASSET_RE.fullmatch(name))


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
def expected_publisher() -> str:
    return (EXPECTED_PUBLISHER or os.environ.get("BUREAU_UPDATE_PUBLISHER", "")).strip()


def can_self_update() -> bool:
    return sys.platform == "win32" and bool(getattr(sys, "frozen", False))


def can_install_update() -> bool:
    """True when this build can download and run an installer automatically."""
    return can_self_update() and (bool(expected_publisher()) or os.environ.get("BUREAU_ALLOW_UNSIGNED_UPDATE") == "1")


def installer_command(path: Path) -> list[str]:
    # /CLOSEAPPLICATIONS stops a running Bureau.exe; /UPDATE=1 makes the installer start the tray again.
    return [str(path), "/SILENT", "/CLOSEAPPLICATIONS", "/NORESTART", "/UPDATE=1"]


def _download(offer: Offer) -> bytes:
    return releases.download(offer, _github_token(), MAX_BYTES)


def _signer_subject(wintrust, state) -> str:
    import ctypes as c
    from ctypes import wintypes as w

    class ProviderCert(c.Structure):
        # Only the first two fields of CRYPT_PROVIDER_CERT are needed.
        _fields_ = [("cbStruct", w.DWORD), ("pCert", c.c_void_p)]

    provider_data = wintrust.WTHelperProvDataFromStateData
    provider_data.argtypes, provider_data.restype = [w.HANDLE], c.c_void_p
    provider_signer = wintrust.WTHelperGetProvSignerFromChain
    provider_signer.argtypes, provider_signer.restype = [c.c_void_p, w.DWORD, w.BOOL, w.DWORD], c.c_void_p
    provider_cert = wintrust.WTHelperGetProvCertFromChain
    provider_cert.argtypes, provider_cert.restype = [c.c_void_p, w.DWORD], c.POINTER(ProviderCert)
    if not state or not (provider := provider_data(state)):
        return ""
    if not (signer := provider_signer(provider, 0, False, 0)):
        return ""
    if not (leaf := provider_cert(signer, 0)) or not leaf.contents.pCert:
        return ""
    name = c.WinDLL("crypt32.dll", winmode=0x800).CertGetNameStringW
    name.argtypes = [c.c_void_p, w.DWORD, w.DWORD, c.c_void_p, w.LPWSTR, w.DWORD]
    name.restype = w.DWORD
    x500 = w.DWORD(3 | 0x02000000)  # CERT_X500_NAME_STR | CERT_NAME_STR_REVERSE_FLAG
    cert = leaf.contents.pCert
    size = name(cert, 2, 0, c.byref(x500), None, 0)   # CERT_NAME_RDN_TYPE, subject
    if size <= 1:
        return ""
    subject = c.create_unicode_buffer(size)
    return subject.value if name(cert, 2, 0, c.byref(x500), subject, size) == size else ""


def _trusted_windows_installer(path: Path, publisher: str) -> bool:
    if not publisher:
        return False
    import ctypes as c
    import uuid
    from ctypes import wintypes as w

    class FileInfo(c.Structure):
        _fields_ = [("cbStruct", w.DWORD), ("pcwszFilePath", w.LPCWSTR),
                    ("hFile", w.HANDLE), ("pgKnownSubject", c.c_void_p)]

    class TrustData(c.Structure):
        _fields_ = [("cbStruct", w.DWORD), ("pPolicyCallbackData", c.c_void_p),
                    ("pSIPClientData", c.c_void_p), ("dwUIChoice", w.DWORD),
                    ("fdwRevocationChecks", w.DWORD), ("dwUnionChoice", w.DWORD),
                    ("pFile", c.POINTER(FileInfo)), ("dwStateAction", w.DWORD),
                    ("hWVTStateData", w.HANDLE), ("pwszURLReference", w.LPWSTR),
                    ("dwProvFlags", w.DWORD), ("dwUIContext", w.DWORD),
                    ("pSignatureSettings", c.c_void_p)]

    wintrust = c.WinDLL("wintrust.dll", winmode=0x800)   # LOAD_LIBRARY_SEARCH_SYSTEM32
    verify = wintrust.WinVerifyTrust
    verify.argtypes, verify.restype = [w.HWND, c.c_void_p, c.POINTER(TrustData)], w.LONG
    # WINTRUST_ACTION_GENERIC_VERIFY_V2 (Authenticode).
    action = (c.c_uint32 * 4).from_buffer_copy(uuid.UUID("00aac56b-cd44-11d0-8cc2-00c04fc295ee").bytes_le)
    file = FileInfo(c.sizeof(FileInfo), str(path.resolve()), None, None)
    trust = TrustData(cbStruct=c.sizeof(TrustData), dwUIChoice=2, fdwRevocationChecks=1,
                      dwUnionChoice=1, pFile=c.pointer(file), dwStateAction=1, dwProvFlags=0x80)
    unattended = c.c_void_p(-1)
    try:
        if verify(unattended, c.byref(action), c.byref(trust)) != 0:
            return False
        return _signer_subject(wintrust, trust.hWVTStateData) == publisher
    finally:
        trust.dwStateAction = 2   # WTD_STATEACTION_CLOSE
        verify(unattended, c.byref(action), c.byref(trust))


def verify_installer(path: Path) -> None:
    publisher = expected_publisher()
    if not publisher:
        raise UpdateError(SIGNING_HINT)
    try:
        if sys.platform == "win32" and _trusted_windows_installer(path, publisher):
            return
    except (AttributeError, OSError, ValueError):
        pass
    raise UpdateError("installer signature verification failed")


def install(offer: Offer, download: Callable[[Offer], bytes] = _download,
            popen: Callable[..., object] = subprocess.Popen, tmp_dir: Path | None = None, *,
            verify: Callable[[Path], None] | None = None, allow_unsigned: bool = False) -> Path:
    """Download, authenticate and launch the installer after confirmation."""
    if not can_self_update():
        raise UpdateError(UPDATE_HINT)
    if not _is_installer(offer.name) or Path(offer.name).name != offer.name or any(c in offer.name for c in '/\\:'):
        raise UpdateError("bad asset name")
    if not offer.sha256 or not releases.HEX64.fullmatch(offer.sha256):
        raise UpdateError("the installer release has no valid SHA-256 checksum")
    unsigned_ok = allow_unsigned or os.environ.get("BUREAU_ALLOW_UNSIGNED_UPDATE") == "1"
    if not unsigned_ok and verify is None and not expected_publisher():
        raise UpdateError(SIGNING_HINT)
    staging = None
    launched = False
    try:
        data = download(offer)
        if len(data) > MAX_BYTES or hashlib.sha256(data).hexdigest() != offer.sha256.lower():
            raise UpdateError("installer does not match the release's SHA-256")
        # mkdtemp uses mode 0700. On older Windows Python, inherit the user's LocalAppData ACL.
        if tmp_dir is None and sys.platform == "win32" and sys.version_info < (3, 13):
            tmp_dir = Path(os.environ.get("LOCALAPPDATA") or Path.home() / "AppData" / "Local")
        staging = Path(tempfile.mkdtemp(prefix="bureau-update-", dir=tmp_dir))
        dest = staging / offer.name
        atomic_write_bytes(dest, data)
        if not unsigned_ok:
            try:
                if (verify or verify_installer)(dest) is False:
                    raise UpdateError("installer signature verification failed")
            except UpdateError:
                raise
            except Exception:
                raise UpdateError("installer signature verification failed") from None
        popen(installer_command(dest), close_fds=True)   # argv list, never a shell
        launched = True
    except (OSError, ValueError) as e:
        raise UpdateError(f"couldn't prepare or start the installer ({type(e).__name__})") from None
    finally:
        if staging is not None and not launched:
            shutil.rmtree(staging, ignore_errors=True)
    return dest


def next_delay_s(interval_h: float, failures: int) -> float:
    """Seconds to the next check: the interval with +-10 % jitter, doubled per failure (max 24 h)."""
    base = min(interval_h * 3600 * (2 ** failures), 24 * 3600)
    return base * random.uniform(0.9, 1.1)


def describe(offer: Offer) -> str:
    return (f"Bureau {offer.version} is available (you have {__version__}).\n\n"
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
    if not can_install_update():
        out(SIGNING_HINT)
        return 0
    if not offer.sha256:
        out("the installer release has no SHA-256 checksum")
        return 1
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
