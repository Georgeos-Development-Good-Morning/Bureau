"""Config file + secret storage.

- Settings live in config.toml in the OS's usual app-config folder.
- The board token lives in the OS keychain via `keyring`
  (Windows Credential Manager / macOS Keychain / Secret Service on Linux).
"""

from __future__ import annotations

import logging
import os
import sys
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

from .providers.base import Shortcut
from .providers.common.transit_stm import Stop, TransitConfig

log = logging.getLogger(__name__)

KEYRING_SERVICE = "bureau"
KEYRING_USER = "board-token"
KEYRING_STM_USER = "stm-api-key"

EXAMPLE = """\
# Bureau companion config

[board]
host = "bureau.local"   # or the board's IP address
port = 80

[display]
lang = "en"             # "en" or "fr"

# Up to 16 buttons on the board's shortcuts page.
# kind: url | app | keys | command | lock
[[shortcuts]]
id = "github"
label = "GitHub"
kind = "url"
target = "https://github.com/Terminator320"
icon = "code"

[[shortcuts]]
id = "vscode"
label = "VS Code"
kind = "app"
target = "code"          # Windows: "code" works if it's on PATH. Mac: "Visual Studio Code"
icon = "terminal"

[[shortcuts]]
id = "mute"
label = "Mic mute"
kind = "keys"
target = "ctrl+shift+m"  # needs: uv sync --extra keys
icon = "mic_off"

[[shortcuts]]
id = "lock"
label = "Lock"
kind = "lock"
icon = "lock"

# Montréal transit (STM) on the board's Transit tab. To turn it on:
#   1. get a free API key at https://portail.developpeurs.stm.info
#   2. run: bureau set-stm-key
#   3. remove the "# " in front of the lines below
# Bus departures also need: uv sync --extra transit
#
# [transit]
# metro = true              # status of the four metro lines
#
# [[transit.stops]]         # up to 6 rows in total
# stop = "52552"            # the 5-digit code on the bus stop sign
# route = "24"              # leave out to list every bus at that stop
# label = "Sherbrooke O"
"""


def config_dir() -> Path:
    if env := os.environ.get("BUREAU_CONFIG_DIR"):
        return Path(env)
    if sys.platform == "win32":
        return Path(os.environ.get("APPDATA", Path.home() / "AppData" / "Roaming")) / "bureau"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / "bureau"
    return Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config")) / "bureau"


@dataclass
class Config:
    host: str = "bureau.local"
    port: int = 80
    lang: str = "en"
    token: str = ""
    shortcuts: list[Shortcut] = field(default_factory=list)
    transit: TransitConfig = field(default_factory=TransitConfig)

    @property
    def url(self) -> str:
        return f"ws://{self.host}:{self.port}/ws"

    def shortcut(self, sid: str) -> Shortcut | None:
        return next((s for s in self.shortcuts if s.id == sid), None)


def get_token() -> str:
    if env := os.environ.get("BUREAU_TOKEN"):
        return env
    try:
        import keyring

        return keyring.get_password(KEYRING_SERVICE, KEYRING_USER) or ""
    except Exception as e:
        log.warning("couldn't read the keychain (%s); set BUREAU_TOKEN instead", e)
        return ""


def set_token(token: str) -> None:
    import keyring

    keyring.set_password(KEYRING_SERVICE, KEYRING_USER, token)


def get_stm_key() -> str:
    if env := os.environ.get("BUREAU_STM_KEY"):
        return env
    try:
        import keyring

        return keyring.get_password(KEYRING_SERVICE, KEYRING_STM_USER) or ""
    except Exception as e:
        log.warning("couldn't read the keychain (%s); set BUREAU_STM_KEY instead", e)
        return ""


def set_stm_key(key: str) -> None:
    import keyring

    keyring.set_password(KEYRING_SERVICE, KEYRING_STM_USER, key)


def load(path: Path | None = None) -> Config:
    path = path or config_dir() / "config.toml"
    raw: dict = {}
    if path.exists():
        with path.open("rb") as f:
            raw = tomllib.load(f)
    else:
        log.info("no config at %s, using defaults (run `bureau init` to create one)", path)

    board = raw.get("board", {})
    display = raw.get("display", {})
    shortcuts = [
        Shortcut(id=s["id"], label=s.get("label", s["id"]), kind=s["kind"],
                 target=s.get("target", ""), icon=s.get("icon", ""))
        for s in raw.get("shortcuts", [])[:16]
    ]
    lang = display.get("lang", "en")
    if lang not in ("en", "fr"):
        log.warning("display.lang must be 'en' or 'fr', got %r", lang)
        lang = "en"
    transit = TransitConfig(lang=lang)
    if "transit" in raw:  # only look for the key when the section is there
        t = raw["transit"]
        transit = TransitConfig(
            api_key=get_stm_key(),
            metro=bool(t.get("metro", True)),
            stops=[Stop(stop=str(s["stop"]), route=str(s.get("route", "")), label=str(s.get("label", "")))
                   for s in t.get("stops", [])],
            lang=lang,
        )
        if not transit.api_key:
            log.warning("[transit] is set but there is no STM key; run `bureau set-stm-key`")
    return Config(
        host=board.get("host", "bureau.local"),
        port=int(board.get("port", 80)),
        lang=lang,
        token=get_token(),
        shortcuts=shortcuts,
        transit=transit,
    )


def write_example(path: Path | None = None) -> Path:
    path = path or config_dir() / "config.toml"
    path.parent.mkdir(parents=True, exist_ok=True)
    if not path.exists():
        path.write_text(EXAMPLE, encoding="utf-8")
    return path
