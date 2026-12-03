"""Shortcut kinds that work the same everywhere. OS runners subclass this and
fill in `open_app` and `lock`."""

from __future__ import annotations

import logging
import shlex
import subprocess
import webbrowser

from ..base import ActionError, Shortcut, ShortcutRunner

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
        """Starts the shortcut; raises ActionError / OSError when it can't be started.

        Returning only means it started (the browser was asked, the process launched):
        nothing here waits for it to finish, and the board says "Started", not "Done".
        """
        # The target can hold a token (a URL with a key, a command line): debug level only.
        log.info("shortcut %s (%s)", s.id, s.kind)
        if s.kind == "url":
            if not webbrowser.open(s.target):
                raise ActionError("not found")      # no browser to hand it to
        elif s.kind == "keys":
            self.press_keys(s.target)
        elif s.kind == "command":
            # Never through a shell: the line is split into a program and its arguments.
            # Windows takes a command line string natively (CreateProcess, no cmd.exe);
            # splitting it with shlex(posix=False) kept the quotes and broke quoted paths.
            try:
                argv = s.target if self.is_windows else shlex.split(s.target)
            except ValueError:                      # an unclosed quote
                raise ActionError("not configured") from None
            if not argv or not str(argv).strip():
                log.warning("shortcut %s has no command", s.id)
                raise ActionError("not configured")
            subprocess.Popen(argv)
        elif s.kind == "app":
            self.open_app(s.target)
        elif s.kind == "lock":
            self.lock()
        else:
            log.warning("unknown shortcut kind %r", s.kind)
            raise ActionError("not supported")

    is_windows = False

    def press_keys(self, combo: str) -> None:
        if not _has_pynput():
            log.warning("key shortcuts need: uv sync --extra keys")
            raise ActionError("missing dependency")
        press_keys(combo)

    def open_app(self, target: str) -> None:
        raise NotImplementedError

    def lock(self) -> None:
        raise NotImplementedError
