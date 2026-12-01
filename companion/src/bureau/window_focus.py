"""Which terminal window a session lives in: is it in front, and bring it to the front.

A session's terminal is found from the process ids its hook recorded (claude_hook.process_chain:
the hook's parents up to the desktop shell). The window is a visible top-level window owned by one
of them; with several (a terminal with many windows is one process) the topmost wins, so a
terminal with several windows may raise the wrong one.

Windows only, through ctypes (no extra dependency). Elsewhere `available()` is False: the board
then shows no "Show" button and the foreground check never clears anything. The pids come from
a file the companion distrusts, so they only ever *select* among existing windows; nothing
here runs a program.
"""

from __future__ import annotations

import logging
import sys
from typing import Sequence

log = logging.getLogger(__name__)

SW_RESTORE = 9
ASFW_ANY = -1


def available() -> bool:
    return sys.platform == "win32"


class _Win:
    """The few user32 calls, with their types set (64-bit handles are not ints by default)."""

    def __init__(self) -> None:
        import ctypes
        from ctypes import wintypes

        self.ctypes, self.wintypes = ctypes, wintypes
        u = self.user32 = ctypes.WinDLL("user32", use_last_error=True)
        k = self.kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        hwnd = wintypes.HWND
        u.GetForegroundWindow.restype = hwnd
        u.GetWindowThreadProcessId.argtypes = [hwnd, ctypes.POINTER(wintypes.DWORD)]
        u.GetWindowThreadProcessId.restype = wintypes.DWORD
        self.enum_proc = ctypes.WINFUNCTYPE(wintypes.BOOL, hwnd, wintypes.LPARAM)
        u.EnumWindows.argtypes = [self.enum_proc, wintypes.LPARAM]
        u.IsWindowVisible.argtypes = [hwnd]
        u.GetWindow.argtypes = [hwnd, wintypes.UINT]
        u.GetWindow.restype = hwnd
        u.GetWindowLongW.argtypes = [hwnd, ctypes.c_int]
        u.GetWindowLongW.restype = wintypes.LONG
        u.IsIconic.argtypes = [hwnd]
        u.ShowWindow.argtypes = [hwnd, ctypes.c_int]
        u.BringWindowToTop.argtypes = [hwnd]
        u.SetForegroundWindow.argtypes = [hwnd]
        u.AllowSetForegroundWindow.argtypes = [wintypes.DWORD]
        u.AttachThreadInput.argtypes = [wintypes.DWORD, wintypes.DWORD, wintypes.BOOL]
        k.GetCurrentThreadId.restype = wintypes.DWORD

    def foreground(self) -> tuple[int | None, int | None]:
        """(window handle, owner process id) of the foreground window; Nones when there is none."""
        hwnd = self.user32.GetForegroundWindow()
        if not hwnd:
            return None, None
        pid = self.wintypes.DWORD(0)
        self.user32.GetWindowThreadProcessId(hwnd, self.ctypes.byref(pid))
        return hwnd, pid.value or None

    def top_level_windows(self) -> list[tuple[int, int]]:
        """(handle, owner pid) of the visible, un-owned windows that are not tool windows, top first."""
        found: list[tuple[int, int]] = []
        GW_OWNER, GWL_EXSTYLE, WS_EX_TOOLWINDOW = 4, -20, 0x80

        def visit(hwnd, _lparam):
            if (self.user32.IsWindowVisible(hwnd) and not self.user32.GetWindow(hwnd, GW_OWNER)
                    and not self.user32.GetWindowLongW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW):
                pid = self.wintypes.DWORD(0)
                self.user32.GetWindowThreadProcessId(hwnd, self.ctypes.byref(pid))
                found.append((hwnd, pid.value))
            return True

        self.user32.EnumWindows(self.enum_proc(visit), 0)
        return found

    def raise_window(self, hwnd: int) -> bool:
        """Restores and brings `hwnd` to the front. Windows lets only the foreground process do
        this, so the companion first joins the input queue of whoever is in front."""
        u = self.user32
        if u.IsIconic(hwnd):
            u.ShowWindow(hwnd, SW_RESTORE)
        u.AllowSetForegroundWindow(ASFW_ANY)
        mine = self.kernel32.GetCurrentThreadId()
        front, _ = self.foreground()
        theirs = u.GetWindowThreadProcessId(front, None) if front else 0
        attached = bool(theirs and theirs != mine and u.AttachThreadInput(mine, theirs, True))
        try:
            u.BringWindowToTop(hwnd)
            ok = bool(u.SetForegroundWindow(hwnd))
        finally:
            if attached:
                u.AttachThreadInput(mine, theirs, False)
        return ok and self.foreground()[0] == hwnd


_win: _Win | None = None


def _api() -> _Win | None:
    global _win
    if _win is None and available():
        try:
            _win = _Win()
        except Exception as e:      # no user32 (a service, a stripped Wine)
            log.debug("window focus unavailable: %s", type(e).__name__)
    return _win


def foreground_pid() -> int | None:
    """The process that owns the window in front, or None (nothing in front, or not Windows)."""
    api = _api()
    if api is None:
        return None
    try:
        return api.foreground()[1]
    except Exception as e:
        log.debug("foreground window: %s", type(e).__name__)
        return None


def find_window(pids: Sequence[int], windows: Sequence[tuple[int, int]]) -> int | None:
    """The window to raise: among `windows` ((handle, pid), top first), one owned by a process in
    `pids`; the pid nearest the end of the chain (the terminal, not the shell) is preferred."""
    for pid in reversed(list(pids)):
        for hwnd, owner in windows:
            if owner == pid:
                return hwnd
    return None


def show(pids: Sequence[int]) -> None:
    """Brings the terminal window of a process chain to the front. Raises NotImplementedError
    where that can't be done, FileNotFoundError when no such window exists (the terminal was
    closed) and PermissionError when Windows refused to raise it (`action_error` turns them
    into the board's "not supported", "not found" and "permission denied")."""
    api = _api()
    if api is None or not pids:
        raise NotImplementedError
    try:
        hwnd = find_window(pids, api.top_level_windows())
        raised = bool(hwnd) and api.raise_window(hwnd)
    except Exception as e:
        log.debug("show window: %s", type(e).__name__)
        raise OSError("failed") from None
    if not hwnd:
        raise FileNotFoundError
    if not raised:
        raise PermissionError
