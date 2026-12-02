"""Config file + secret storage.

- Settings live in config.toml in the OS's usual app-config folder.
- The board token lives in the OS keychain via `keyring`
  (Windows Credential Manager / macOS Keychain / Secret Service on Linux).
"""

from __future__ import annotations

import datetime
import logging
import os
import sys
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

from .paths import config_dir  # noqa: F401  (re-exported: config.config_dir())
from .protocol import board_can_send_id
from .providers.base import Shortcut
from .providers.common.claude import ClaudeConfig
from .providers.common.countdowns import CountdownConfig
from .providers.common.github import GithubConfig
from .providers.common.lights import LightConfig
from .providers.common.lyrics import LyricsConfig
from .providers.common.transit_app import AppStop, TransitAppConfig, parse_window
from .providers.common.transit_stm import Stop, TransitConfig
from .providers.common.uptime import Site
from .tls import load_cert

log = logging.getLogger(__name__)

# The one place that says where releases come from (updates.py, selfupdate.py).
# `[updates] repo = "owner/name"` overrides it. Kept here, not in updates.py, so that
# config.py doesn't import updates.py (which imports ota.py, which imports pairing.py,
# which imports config.py).
RELEASES_REPO = "Georgeos-Development-Good-Morning/Bureau"

KEYRING_SERVICE = "bureau"


@dataclass(frozen=True)
class Secret:
    """One value kept in the OS keychain (or an environment variable instead). One row here drives
    reading and writing it, the log filter, `bureau doctor` and its `set-*` command."""
    name: str          # how code asks for it: get_secret("github")
    env: str           # the environment variable that overrides the keychain
    keyring_user: str  # its entry in the keychain
    attr: str          # where it sits in a loaded Config ("github.token")
    label: str         # `bureau doctor`
    command: str       # the `bureau set-*` subcommand
    prompt: str
    help: str

    def value(self, cfg: "Config") -> str:
        obj = cfg
        for part in self.attr.split("."):
            obj = getattr(obj, part)
        return obj


SECRETS = (
    Secret("token", "BUREAU_TOKEN", "board-token", "token", "board token", "set-token", "Board token: ",
           "store a board token by hand in the OS keychain (pairing is easier)"),
    Secret("stm", "BUREAU_STM_KEY", "stm-api-key", "transit.api_key", "STM key", "set-stm-key", "STM API key: ",
           "store the STM (Montréal transit) API key in the OS keychain"),
    Secret("transit", "BUREAU_TRANSIT_KEY", "transit-app-api-key", "transit_app.api_key", "Transit key",
           "set-transit-key", "Transit API key: ", "store a Transit app (transitapp.com) API key in the OS keychain"),
    Secret("github", "BUREAU_GITHUB_TOKEN", "github-token", "github.token", "GitHub token", "set-github-token",
           "GitHub token: ", "store a GitHub personal access token in the OS keychain"),
    Secret("govee", "BUREAU_GOVEE_KEY", "govee-api-key", "govee_api_key", "Govee API key", "set-govee-key",
           "Govee API key: ", "store a Govee API key in the OS keychain (for light scenes)"),
)
_BY_NAME = {s.name: s for s in SECRETS}

EXAMPLE = """\
# Bureau companion config

[board]
host = "bureau.local"   # or the board's IP address
port = 80
# tls_port = 443        # the board's HTTPS port, used once `bureau pair` has saved its certificate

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

# Or, with a Transit app API key (transitapp.com) instead of an STM one. Free keys allow
# 1,500 calls a month, so departures are fetched only in the hours below, spread evenly
# over the month (one call covers every stop), and counted down in between.
#   1. run: bureau set-transit-key
#   2. run: bureau transit-find 45.5017,-73.5673   (your latitude,longitude: lists nearby
#      stops with their ids; uses 2 calls)
#   3. remove the "# " in front of the lines below
#
# [transit_app]
# hours = ["mon-fri 06:30-09:30", "mon-fri 15:30-18:30"]   # leave out for all day, every day
# monthly_calls = 1500
#
# [[transit_app.stops]]     # up to 6 rows in total; a metro station also gives that line's status
# stop = "STM:52552"        # the id `bureau transit-find` shows
# route = "24"              # leave out to list every route at that stop
# label = "Sherbrooke O"

# GitHub tab: your contribution chart, open pull requests and issues, CI status.
#   1. create a personal access token at https://github.com/settings/tokens (read-only is enough)
#   2. run: bureau set-github-token
#   3. remove the "# " in front of the lines below
#
# [github]
# repos = ["you/project"]   # up to 4 repositories whose latest CI run is shown

# Lights tab, up to 6 lights.
#
# Govee: turn on "LAN Control" for the light in the Govee Home app, then run
# `bureau govee-scan --add`: it finds your lights, asks you to name them and
# adds them here. Lights are found by device id, so their address can change.
# [[lights]]
# id = "desk"
# name = "Desk lamp"
# kind = "govee"
# device = "1F:80:C5:32:32:36:72:4E"   # or ip = "192.168.1.50" for a fixed address
# The board can also set a Govee light's colour. For its scenes as well, get an API
# key (Govee Home app > Profile > Settings > Apply for API Key), run
# `bureau set-govee-key`, and optionally pick which scenes the board offers (up to 8):
# scenes = ["Sunrise", "Aurora", "Movie night"]   # leave out for the first ones Govee lists
#
# Govee lights without LAN Control, over this computer's Bluetooth (in range of it, and
# with --extra bluetooth added to your usual `uv sync`): `bureau govee-scan --ble --add`
# writes these.
# [[lights]]
# id = "tv-strip"
# name = "TV strip"
# kind = "govee-ble"
# address = "A4:C1:38:12:34:56"
# sku = "H6102"
#
# Apple Home (Mac only): make shortcuts in the Shortcuts app that control your
# lights, and name them here. Two shortcuts make a switch; one makes a scene button.
# [[lights]]
# id = "bedroom"
# name = "Bedroom"
# kind = "apple"
# on = "Bedroom on"
# off = "Bedroom off"
#
# [[lights]]
# id = "movie"
# name = "Movie time"
# kind = "apple"
# shortcut = "Movie time"

# Agenda tab: days until deadlines and events.
#
# [countdowns]
# urls = ["https://calendar.google.com/calendar/ical/.../basic.ics"]   # calendar feeds (ICS)
# days = 90                 # how far ahead to look
#
# [[countdowns.events]]     # or write dates here
# title = "Client launch"
# date = 2026-12-15

# Claude Code: plan usage and which sessions need you (permission, input).
#   1. run: bureau claude-setup          (shows what it adds to ~/.claude/settings.json)
#   2. run: bureau claude-setup --write  (adds it, keeping your hooks and status line)
#   3. remove the "# " in front of the lines below
#
# [claude]
# enabled = true
# done_delay_s = 30       # a finished turn flashes the lights only if it still waits after this long
# token_stats = true      # token totals on the Agents page, counted from ~/.claude/projects (counts only)

# Synced lyrics on the Music page (off by default). Turning this on sends the artist, title,
# album and length of what is playing to lrclib.net (https://lrclib.net), which has the lyrics;
# nothing else is sent. Found lyrics are kept in lyrics-cache.json next to this file.
#
# [media]
# lyrics = true

# Agenda tab: are these websites up? Checked every minute, up to 6.
#
# [[sites]]
# name = "Client A"
# url = "https://example.com"

# Firmware from GitHub Releases: a few times a day the companion looks for a newer version and,
# if there is one, the board asks "Update available ... Install now?". Nothing is downloaded or
# installed until you tap Install on the board. `bureau check-update` only prints what it finds.
#
# [updates]
# firmware = true          # false: never look
# interval_h = 6           # hours between looks (1-168), for the firmware and the companion
# companion = true         # also offer new companion versions in the tray (on in the installed build)
# repo = "owner/name"      # where releases are (the default is this project's)
"""


class ConfigError(ValueError):
    """config.toml has something the companion can't use; the text says where."""


@dataclass
class UpdatesConfig:
    """`[updates]`: firmware found on GitHub Releases is offered to the board (its own tap
    always decides; nothing installs unasked)."""
    firmware: bool = True
    interval_h: float = 6.0     # 1-168; both updaters (firmware here, the companion's own: selfupdate.py)
    repo: str = RELEASES_REPO
    companion: bool = False     # offer the companion's own update (tray); on by default in the installed build


@dataclass
class Config:
    host: str = "bureau.local"
    port: int = 80              # plain ws:// and http://, before the board's certificate is saved
    tls_port: int = 443         # wss:// and https://, once it is (tls.py)
    board_cert: str = ""        # the board's certificate (PEM) from `bureau pair`; "" = not encrypted
    token: str = ""
    shortcuts: list[Shortcut] = field(default_factory=list)
    transit: TransitConfig = field(default_factory=TransitConfig)
    transit_app: TransitAppConfig = field(default_factory=TransitAppConfig)
    github: GithubConfig = field(default_factory=GithubConfig)
    lights: list[LightConfig] = field(default_factory=list)
    skipped_lights: list[str] = field(default_factory=list)   # why each unusable [[lights]] entry was left out
    govee_api_key: str = ""   # scenes for Govee lights (cloud); colours work without it
    countdowns: CountdownConfig = field(default_factory=CountdownConfig)
    sites: list[Site] = field(default_factory=list)
    claude: ClaudeConfig = field(default_factory=ClaudeConfig)
    lyrics: LyricsConfig = field(default_factory=LyricsConfig)
    updates: UpdatesConfig = field(default_factory=UpdatesConfig)

    def shortcut(self, sid: str) -> Shortcut | None:
        return next((s for s in self.shortcuts if s.id == sid), None)


def get_secret(name: str) -> str:
    """The value of a Secret: its environment variable if set, else the OS keychain, else ""."""
    sec = _BY_NAME[name]
    if env := os.environ.get(sec.env):
        return env
    try:
        import keyring

        return keyring.get_password(KEYRING_SERVICE, sec.keyring_user) or ""
    except Exception as e:
        log.warning("couldn't read the keychain (%s); set %s instead", e, sec.env)
        return ""


def set_secret(name: str, value: str) -> None:
    import keyring

    keyring.set_password(KEYRING_SERVICE, _BY_NAME[name].keyring_user, value)


def get_token() -> str:
    return get_secret("token")


def github_token(cfg: Config) -> str:
    """The GitHub token for the updaters (firmware and self-update): the one from `[github]`, else
    the keychain's, so a private releases repo doesn't need a `[github]` section."""
    return cfg.github.token or get_secret("github")


def set_token(token: str) -> None:
    set_secret("token", token)


def load(path: Path | None = None) -> Config:
    path = path or config_dir() / "config.toml"
    raw: dict = {}
    if path.exists():
        try:
            with path.open("rb") as f:
                raw = tomllib.load(f)
        except tomllib.TOMLDecodeError as e:
            raise ConfigError(f"{path.name}: not valid TOML ({e})") from None
        _check_permissions(path, raw)
    else:
        log.info("no config at %s, using defaults (run `bureau init` to create one)", path)

    try:
        return _build(raw, path.parent)
    except ConfigError:
        raise
    except KeyError as e:
        raise ConfigError(f"config.toml: a section is missing the required setting {e.args[0]!r}") from None
    except (ValueError, TypeError, AttributeError) as e:
        raise ConfigError(f"config.toml: a setting has the wrong kind of value ({type(e).__name__}: {e})") from None


def _build(raw: dict, folder: Path) -> Config:
    """`folder`: where config.toml was looked for; files the companion keeps go next to it."""
    board = raw.get("board", {})
    shortcuts = [
        Shortcut(id=s["id"], label=s.get("label", s["id"]), kind=s["kind"],
                 target=s.get("target", ""), icon=s.get("icon", ""))
        for s in raw.get("shortcuts", [])[:16]
    ]
    # The board is English only; an old [display] lang setting is ignored.
    transit = TransitConfig()
    if "transit" in raw:  # only look for the key when the section is there
        t = raw["transit"]
        transit = TransitConfig(
            api_key=get_secret("stm"),
            metro=bool(t.get("metro", True)),
            stops=[Stop(stop=str(s["stop"]), route=str(s.get("route", "")), label=str(s.get("label", "")))
                   for s in t.get("stops", [])],
        )
        if not transit.api_key:
            log.warning("[transit] is set but there is no STM key; run `bureau set-stm-key`")
    transit_app = TransitAppConfig()
    if "transit_app" in raw:  # only look for the key when the section is there
        t = raw["transit_app"]
        hours = t.get("hours", [])
        transit_app = TransitAppConfig(
            api_key=get_secret("transit"),
            stops=[AppStop(stop=str(s["stop"]), route=str(s.get("route", "")), label=str(s.get("label", "")))
                   for s in t.get("stops", [])],
            windows=[parse_window(str(h)) for h in ([hours] if isinstance(hours, str) else hours)],
            monthly_calls=max(1, int(t.get("monthly_calls", 1500))),
            reserve=max(0, int(t.get("reserve", 50))),
            min_interval_s=max(60.0, float(t.get("min_interval_s", 180))),
            metro=bool(t.get("metro", True)),
            state=folder / "transit-app-state.json",
        )
        if not transit_app.api_key:
            log.warning("[transit_app] is set but there is no key; run `bureau set-transit-key`")
    github = GithubConfig()
    if "github" in raw:  # only look for the token when the section is there
        github = GithubConfig(token=get_secret("github"),
                              repos=[str(r) for r in raw["github"].get("repos", [])])
        if not github.token:
            log.warning("[github] is set but there is no token; run `bureau set-github-token`")

    def scene_names(x: dict) -> tuple[str, ...]:
        names = x.get("scenes", [])
        return tuple(str(n) for n in ([names] if isinstance(names, str) else names))

    lights = []
    skipped_lights = []
    for n, x in enumerate(raw.get("lights", []), 1):
        lid = str(x["id"])
        if not board_can_send_id(lid):
            # The board drops such a light (PROTOCOL.md, `lights`), so it would never show.
            why = (f"light {n} ({str(x.get('name', ''))!r}): its id is over 23 bytes or has control "
                   "characters, which the board drops; it is left out")
            log.warning("%s", why)
            skipped_lights.append(why)
            continue
        lights.append(
            LightConfig(id=lid, name=str(x.get("name", x["id"])), kind=str(x.get("kind", "")),
                        ip=str(x.get("ip", "")), device=str(x.get("device", "")), shortcut=str(x.get("shortcut", "")),
                        on=str(x.get("on", "")), off=str(x.get("off", "")), sku=str(x.get("sku", "")),
                        scenes=scene_names(x), address=str(x.get("address", "")), dialect=str(x.get("dialect", ""))))
    # Only look for the key when there is a Govee light to use it for.
    govee_api_key = get_secret("govee") if any(c.kind == "govee" for c in lights) else ""
    cd = raw.get("countdowns", {})
    events = []
    for e in cd.get("events", []):
        when = e.get("date")
        if isinstance(when, datetime.datetime):
            when = when.date()
        if isinstance(when, str):
            try:
                when = datetime.date.fromisoformat(when)
            except ValueError:
                when = None
        if isinstance(when, datetime.date):
            events.append((str(e.get("title", "?")), when))
        else:
            log.warning("countdown %r needs a date like 2026-12-15", e.get("title"))
    countdowns = CountdownConfig(urls=[str(u) for u in cd.get("urls", [])], events=events,
                                 days=int(cd.get("days", 90)))
    cl = raw.get("claude", {})
    enabled = isinstance(cl, dict) and cl.get("enabled") is True
    # The plan usage omp keeps (`omp usage`) is read too unless `omp_usage = false`. Sessions
    # and usage are kept next to config.toml so a companion restart doesn't forget them.
    # `flash_lights = ["desk"]`: those lights turn orange for 5 s when a session starts needing
    # you (`flash_on` narrows when: a permission prompt, a question, a finished turn), and red
    # when the current session's usage reaches `usage_alert_pct` (90; 0 turns that off).
    raw_lights = cl.get("flash_lights", []) if enabled else []
    raw_lights = [raw_lights] if isinstance(raw_lights, str) else raw_lights   # "desk" means ["desk"]
    flash_lights = tuple(str(x) for x in raw_lights if isinstance(x, str) and x) if isinstance(raw_lights, list) else ()
    flash_on = tuple(s for s in (cl.get("flash_on", ClaudeConfig.flash_on) if enabled else ())
                     if s in ("permission", "question", "input"))
    usage_alert_pct = max(0, min(100, int(cl.get("usage_alert_pct", 90)))) if flash_lights else 0
    # A finished turn waits `done_delay_s` (30; 0: no wait) before the lights flash; a permission
    # request or a question never waits. `token_stats = false` stops reading the transcripts.
    delay = cl.get("done_delay_s", ClaudeConfig.done_delay_s) if enabled else ClaudeConfig.done_delay_s
    done_delay_s = float(max(0, min(3600, delay))) if isinstance(delay, (int, float)) and not isinstance(delay, bool) \
        and delay == delay else ClaudeConfig.done_delay_s
    claude = ClaudeConfig(enabled=enabled, omp_usage=enabled and cl.get("omp_usage", True) is not False,
                          state=folder / "claude-state.json" if enabled else None,
                          flash_lights=flash_lights, flash_on=flash_on, usage_alert_pct=usage_alert_pct,
                          done_delay_s=done_delay_s, token_stats=enabled and cl.get("token_stats", True) is not False)
    # Synced lyrics (opt-in): lrclib.net is told the artist, title, album and length of each track.
    media = raw.get("media", {})
    lyrics_on = isinstance(media, dict) and media.get("lyrics") is True
    lyrics = LyricsConfig(enabled=lyrics_on, cache=folder / "lyrics-cache.json" if lyrics_on else None)
    sites = [Site(name=str(s.get("name", s["url"])), url=str(s["url"])) for s in raw.get("sites", [])]
    up = raw.get("updates", {})
    updates = UpdatesConfig(firmware=bool(up.get("firmware", True)),
                            interval_h=min(max(float(up.get("interval_h", 6.0)), 1.0), 168.0),
                            repo=str(up.get("repo", RELEASES_REPO)),
                            companion=up["companion"] if isinstance(up.get("companion"), bool)
                            else bool(getattr(sys, "frozen", False)))
    return Config(
        host=board.get("host", "bureau.local"),
        port=int(board.get("port", 80)),
        tls_port=int(board.get("tls_port", 443)),
        board_cert=load_cert(folder),
        token=get_token(),
        shortcuts=shortcuts,
        transit=transit,
        transit_app=transit_app,
        github=github,
        lights=lights,
        govee_api_key=govee_api_key,
        skipped_lights=skipped_lights,
        countdowns=countdowns,
        sites=sites,
        claude=claude,
        lyrics=lyrics,
        updates=updates,
    )


def write_example(path: Path | None = None) -> Path:
    path = path or config_dir() / "config.toml"
    path.parent.mkdir(parents=True, exist_ok=True)
    if not path.exists():
        path.write_text(EXAMPLE, encoding="utf-8")
        if os.name == "posix":
            # Calendar feed addresses in here are secrets: owner-only, like ~/.ssh files.
            path.chmod(0o600)
    return path


def secrets(cfg: Config) -> list[str]:
    """Every secret value in a loaded config, for the log filter."""
    return [*(sec.value(cfg) for sec in SECRETS), *cfg.countdowns.urls]


def secret_sources(cfg: Config) -> dict[str, tuple[str, str]]:
    """label -> (value, where it came from). For `bureau doctor`; callers must not print values."""
    return {sec.label: (sec.value(cfg), f"${sec.env}" if os.environ.get(sec.env) else "OS keychain")
            for sec in SECRETS}


def _check_permissions(path: Path, raw: dict) -> None:
    if os.name != "posix" or not raw.get("countdowns", {}).get("urls"):
        return
    try:
        mode = path.stat().st_mode
    except OSError:
        return
    if mode & 0o077:
        log.warning("%s holds calendar feed addresses (secrets) but other users can read it; "
                    "run: chmod 600 \"%s\"", path.name, path)
