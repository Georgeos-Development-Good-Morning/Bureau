"""`bureau autostart --enable | --disable | --status`: start the companion at login.

Per user, never needs administrator rights:

- macOS: a LaunchAgent, ~/Library/LaunchAgents/com.bureau.companion.plist
- Windows: a value in HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run, running
  pythonw.exe (no console window). Chosen over a Startup-folder shortcut, which
  needs COM to write a .lnk; the Run key is one registry value.
- Linux: a systemd user unit, ~/.config/systemd/user/bureau.service

Each starts `<this python> -m bureau run`, so it keeps working from the same
virtual environment `uv sync` made. With `--tray` (the default on Windows when the tray extra
is installed, and in the installed Bureau.exe) it starts `bureau tray` instead: the same
companion, in a tray icon. Only one companion can run at a time (single_instance.py).
"""

from __future__ import annotations

import os
import plistlib
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Callable, Protocol

LABEL = "com.bureau.companion"
UNIT = "bureau.service"
RUN_KEY = r"Software\Microsoft\Windows\CurrentVersion\Run"
RUN_VALUE = "Bureau"


def frozen() -> bool:
    """True in the PyInstaller build (Bureau.exe / bureau-cli.exe)."""
    return bool(getattr(sys, "frozen", False))


def tray_available() -> bool:
    """Whether `bureau tray` can run here: installed build, or pystray and pillow importable."""
    if frozen():
        return True
    import importlib.util

    return all(importlib.util.find_spec(m) is not None for m in ("pystray", "PIL"))


def command(python: str | None = None, tray: bool = False) -> list[str]:
    if frozen() and python is None:
        # The installed build: the windowed exe is the tray (and also runs `run` without a console).
        return [str(Path(sys.executable).with_name("Bureau.exe"))] + ([] if tray else ["run"])
    return [python or sys.executable, "-m", "bureau", "tray" if tray else "run"]


def _env() -> dict[str, str]:
    """Settings the login item must carry over (only where they were set)."""
    return {k: os.environ[k] for k in ("BUREAU_CONFIG_DIR",) if os.environ.get(k)}


Runner = Callable[[list[str]], int]


def _run(cmd: list[str]) -> int:
    # A list, never a shell: nothing here is ever parsed by one.
    try:
        return subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False).returncode
    except OSError:
        return 127


@dataclass
class Status:
    installed: bool
    running: bool | None   # None: unknown on this OS
    where: str

    def describe(self) -> str:
        if not self.installed:
            return f"autostart is off ({self.where} not present)"
        state = "" if self.running is None else (", running now" if self.running else ", not running now")
        return f"autostart is on ({self.where}){state}"


# ---- macOS ----------------------------------------------------------------------------------
class MacLaunchAgent:
    def __init__(self, home: Path | None = None, run: Runner = _run, uid: int | None = None,
                 python: str | None = None, log_dir: Path | None = None, tray: bool = False) -> None:
        self.tray = tray
        self.home = home or Path.home()
        self.run = run
        self.uid = os.getuid() if uid is None and hasattr(os, "getuid") else (uid or 0)
        self.python = python
        self.log_dir = log_dir

    @property
    def path(self) -> Path:
        return self.home / "Library" / "LaunchAgents" / f"{LABEL}.plist"

    def plist(self) -> dict:
        from .paths import config_dir

        logs = self.log_dir or config_dir()
        p = {
            "Label": LABEL,
            "ProgramArguments": command(self.python, self.tray),
            "RunAtLoad": True,
            # Restarted if it crashes, not after a clean exit.
            "KeepAlive": {"SuccessfulExit": False},
            "ProcessType": "Background",
            "StandardOutPath": str(logs / "companion.log"),
            "StandardErrorPath": str(logs / "companion.log"),
        }
        if env := _env():
            p["EnvironmentVariables"] = env
        return p

    def enable(self) -> str:
        self.path.parent.mkdir(parents=True, exist_ok=True)
        (self.log_dir or self._config_dir()).mkdir(parents=True, exist_ok=True)
        with self.path.open("wb") as f:
            plistlib.dump(self.plist(), f)
        domain = f"gui/{self.uid}"
        self.run(["launchctl", "bootout", f"{domain}/{LABEL}"])   # an older copy, if loaded
        if self.run(["launchctl", "bootstrap", domain, str(self.path)]) != 0:
            self.run(["launchctl", "load", "-w", str(self.path)])  # older macOS
        return f"installed {self.path}; the companion starts now and at every login"

    def disable(self) -> str:
        self.run(["launchctl", "bootout", f"gui/{self.uid}/{LABEL}"])
        if self.path.exists():
            self.path.unlink()
            return f"removed {self.path}"
        return "autostart was already off"

    def status(self) -> Status:
        installed = self.path.exists()
        running = installed and self.run(["launchctl", "print", f"gui/{self.uid}/{LABEL}"]) == 0
        return Status(installed, running if installed else None, str(self.path))

    @staticmethod
    def _config_dir() -> Path:
        from .paths import config_dir

        return config_dir()


# ---- Windows --------------------------------------------------------------------------------
class Registry(Protocol):
    def get(self) -> str | None: ...
    def set(self, value: str) -> None: ...
    def delete(self) -> bool: ...


class WinRunKey:
    """HKCU ...\\Run value, through winreg (Windows only).

    `key` and `name` are only changed by the Windows CI smoke test, which writes
    under a scratch key instead of the real Run key."""

    def __init__(self, key: str = RUN_KEY, name: str = RUN_VALUE) -> None:
        self.key, self.name = key, name

    def get(self) -> str | None:
        import winreg  # type: ignore[import-not-found]

        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, self.key) as k:
                return str(winreg.QueryValueEx(k, self.name)[0])
        except OSError:
            return None

    def set(self, value: str) -> None:
        import winreg  # type: ignore[import-not-found]

        with winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, self.key, 0, winreg.KEY_SET_VALUE) as k:
            winreg.SetValueEx(k, self.name, 0, winreg.REG_SZ, value)

    def delete(self) -> bool:
        import winreg  # type: ignore[import-not-found]

        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, self.key, 0, winreg.KEY_SET_VALUE) as k:
                winreg.DeleteValue(k, self.name)
            return True
        except OSError:
            return False


def pythonw(python: str | None = None) -> str:
    """pythonw.exe next to python.exe (no console window), when it exists."""
    exe = Path(python or sys.executable)
    w = exe.with_name("pythonw.exe")
    return str(w) if w.exists() else str(exe)


def _quote(arg: str) -> str:
    return f'"{arg}"' if (" " in arg or "\t" in arg) and not arg.startswith('"') else arg


class WindowsRun:
    def __init__(self, registry: Registry | None = None, python: str | None = None,
                 tray: bool = False) -> None:
        self.registry = registry or WinRunKey()
        self.python = python
        self.tray = tray

    def value(self) -> str:
        # pythonw (no console window) only matters outside the installed build.
        cmd = command(pythonw(self.python) if not frozen() else None, self.tray)
        return " ".join([_quote(cmd[0])] + cmd[1:])

    def enable(self) -> str:
        self.registry.set(self.value())
        extra = " (BUREAU_CONFIG_DIR is not passed on: set it as a user environment variable)" if _env() else ""
        return f"added HKCU\\{RUN_KEY}\\{RUN_VALUE}; the companion starts at your next login{extra}"

    def disable(self) -> str:
        return f"removed HKCU\\{RUN_KEY}\\{RUN_VALUE}" if self.registry.delete() else "autostart was already off"

    def status(self) -> Status:
        return Status(self.registry.get() is not None, None, f"HKCU\\{RUN_KEY}\\{RUN_VALUE}")


# ---- Linux ----------------------------------------------------------------------------------
def _systemd_quote(arg: str) -> str:
    if any(c in arg for c in "\r\n\x00"):
        raise ValueError("invalid character in systemd unit value")
    arg = arg.replace("%", "%%")
    if not any(c in arg for c in ' \t"\\'):
        return arg
    return '"' + arg.replace("\\", "\\\\").replace('"', '\\"') + '"'


class SystemdUser:
    def __init__(self, config_home: Path | None = None, run: Runner = _run, python: str | None = None,
                 tray: bool = False) -> None:
        self.tray = tray
        base = config_home or Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
        self.dir = base / "systemd" / "user"
        self.run = run
        self.python = python

    @property
    def path(self) -> Path:
        return self.dir / UNIT

    def unit(self) -> str:
        lines = [
            "[Unit]",
            "Description=Bureau desk display companion",
            "After=network-online.target",
            "Wants=network-online.target",
            "",
            "[Service]",
            "ExecStart=" + " ".join(_systemd_quote(a) for a in command(self.python, self.tray)),
            "Restart=on-failure",
            "RestartSec=10",
        ]
        lines += [f"Environment={_systemd_quote(f'{k}={v}')}" for k, v in _env().items()]
        lines += ["", "[Install]", "WantedBy=default.target", ""]
        return "\n".join(lines)

    def enable(self) -> str:
        self.dir.mkdir(parents=True, exist_ok=True)
        self.path.write_text(self.unit(), encoding="utf-8")
        self.run(["systemctl", "--user", "daemon-reload"])
        if self.run(["systemctl", "--user", "enable", "--now", UNIT]) != 0:
            return (f"wrote {self.path}, but `systemctl --user enable --now {UNIT}` failed; "
                    "is systemd running for your user?")
        return f"installed {self.path}; the companion runs now and at every login"

    def disable(self) -> str:
        self.run(["systemctl", "--user", "disable", "--now", UNIT])
        if self.path.exists():
            self.path.unlink()
            self.run(["systemctl", "--user", "daemon-reload"])
            return f"removed {self.path}"
        return "autostart was already off"

    def status(self) -> Status:
        installed = self.path.exists()
        running = installed and self.run(["systemctl", "--user", "is-active", "--quiet", UNIT]) == 0
        return Status(installed, running if installed else None, str(self.path))


def for_this_os(platform: str | None = None, tray: bool = False):
    platform = platform or sys.platform
    if platform == "darwin":
        return MacLaunchAgent(tray=tray)
    if platform == "win32":
        return WindowsRun(tray=tray)
    return SystemdUser(tray=tray)


def main(enable: bool = False, disable: bool = False, out=print, item=None, tray: bool | None = None) -> int:
    """`tray`: True/False when asked for; None picks the tray on Windows when it is available."""
    if tray is None:
        tray = sys.platform == "win32" and tray_available()
    item = item or for_this_os(tray=tray)
    try:
        if enable:
            out(("with the tray icon: " if getattr(item, "tray", False) else "") + item.enable())
        elif disable:
            out(item.disable())
        out(item.status().describe())
    except (OSError, ValueError) as e:
        out(f"autostart failed: {e}")
        return 1
    return 0
