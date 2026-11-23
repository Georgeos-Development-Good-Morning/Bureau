"""Shortcut kinds that work the same everywhere. OS runners subclass this and
fill in `open_app` and `lock`."""

from __future__ import annotations

import logging
import shlex
import subprocess
import webbrowser

from ..base import Shortcut, ShortcutRunner

log = logging.getLogger(__name__)


def press_keys(combo: str) -> None:
    """Press a combo like 'ctrl+shift+m'. Needs the `keys` extra (pynput)."""
    from pynput.keyboard import Controller, Key, KeyCode

    kb = Controller()
    keys = []
    for part in combo.lower().split("+"):
        part = part.strip()
        alias = {"ctrl": "ctrl", "control": "ctrl", "win": "cmd", "super": "cmd",
                 "command": "cmd", "option": "alt", "return": "enter", "esc": "esc"}.get(part, part)
        keys.append(getattr(Key, alias) if hasattr(Key, alias) else KeyCode.from_char(alias))
    for k in keys:
        kb.press(k)
    for k in reversed(keys):
        kb.release(k)


def _has_pynput() -> bool:
    try:
        import pynput  # noqa: F401
    except Exception:
        return False
    return True


class BaseShortcutRunner(ShortcutRunner):
    @property
    def capabilities(self) -> set[str]:
        return {"shortcuts"}

    def run(self, s: Shortcut) -> None:
        log.info("shortcut %s (%s: %s)", s.id, s.kind, s.target)
        if s.kind == "url":
            webbrowser.open(s.target)
        elif s.kind == "keys":
            if not _has_pynput():
                log.warning("key shortcuts need: uv sync --extra keys")
                return
            press_keys(s.target)
        elif s.kind == "command":
            subprocess.Popen(shlex.split(s.target, posix=not self.is_windows))
        elif s.kind == "app":
            self.open_app(s.target)
        elif s.kind == "lock":
            self.lock()
        else:
            log.warning("unknown shortcut kind %r", s.kind)

    is_windows = False

    def open_app(self, target: str) -> None:
        raise NotImplementedError

    def lock(self) -> None:
        raise NotImplementedError
