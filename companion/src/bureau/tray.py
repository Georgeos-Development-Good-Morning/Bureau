"""`bureau tray`: the companion with a tray icon.

The companion (asyncio) runs in a worker thread; pystray owns the main thread. The icon's
colour shows the connection (connected / connecting / board busy / error). The menu: a status
line, open the config folder, edit config.toml, restart the companion, pair, start at login,
update (when one is offered), quit.

Needs the `tray` extra (pystray, pillow). The logic below (states, actions, the runner) does
not import either, so it is tested without them.
"""

from __future__ import annotations

import asyncio
import logging
import os
import subprocess
import sys
import threading
from pathlib import Path
from typing import Callable

from . import __version__, autostart, selfupdate
from .paths import config_dir

log = logging.getLogger(__name__)

NO_TRAY = "the tray icon needs the tray extra: `uv sync --extra tray` (pystray and pillow)"
INITIAL_UPDATE_DELAY_S = 60.0       # separate the GitHub check from launch + keychain read
TRAY_WINDOW_TITLE = "BureauCompanionTray"
WM_SETTEXT = 0x000C
WM_GETTEXT = 0x000D
WM_GETTEXTLENGTH = 0x000E
WM_CLOSE = 0x0010
WM_QUERYENDSESSION = 0x0011
WM_ENDSESSION = 0x0016

# state -> (menu label, icon colour)
STATES: dict[str, tuple[str, str]] = {
    "connecting": ("Connecting to the board...", "#d9a400"),
    "connected": ("Connected", "#2fb344"),
    "busy": ("Board is used by another companion", "#e8710a"),
    "error": ("Problem: see the log", "#d63939"),
    "unpaired": ("Board pairing required", "#d63939"),
    "credentials": ("Board credentials need attention", "#d63939"),
    "stopped": ("Stopped", "#8a8f98"),
}


def describe_state(state: str, detail: str = "") -> tuple[str, str]:
    """(text, colour) for a companion state; unknown states look like an error, never like fine."""
    label, colour = STATES.get(state, STATES["error"])
    text = f"{label}: {detail}" if detail and state != "connected" else label
    if state == "connected" and detail:
        text = f"{label} ({detail})"
    return text[:120], colour


def tooltip(state: str, detail: str = "") -> str:
    return f"Bureau - {describe_state(state, detail)[0]}"[:127]   # Windows tooltips hold 127 characters


def make_icon(colour: str, size: int = 64):
    """A rounded dark tile with a coloured status dot (needs pillow)."""
    from PIL import Image, ImageDraw

    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle((2, 2, size - 3, size - 3), radius=size // 5, fill="#22262e")
    d.rectangle((size * 0.22, size * 0.28, size * 0.78, size * 0.62), outline="#e6e8ec", width=max(2, size // 20))
    d.ellipse((size * 0.55, size * 0.55, size * 0.92, size * 0.92), fill=colour, outline="#22262e", width=max(2, size // 24))
    return img


def console_command(*args: str) -> list[str]:
    """argv that opens `bureau <args>` in a console (the tray itself has none)."""
    if autostart.frozen():
        return [str(Path(sys.executable).with_name("bureau-cli.exe")), *args]
    exe = Path(sys.executable)
    py = exe.with_name("python.exe")        # pythonw has no console
    return [str(py if py.exists() else exe), "-m", "bureau", *args]


def _open_path(path: Path) -> None:
    if sys.platform == "win32":
        os.startfile(str(path))  # type: ignore[attr-defined]
    else:
        subprocess.Popen(["open" if sys.platform == "darwin" else "xdg-open", str(path)])


def ask_yes_no(text: str, title: str = "Bureau") -> bool:
    if sys.platform != "win32":
        return False
    import ctypes

    MB_YESNO, MB_ICONQUESTION, MB_TOPMOST, IDYES = 0x4, 0x20, 0x40000, 6
    return ctypes.windll.user32.MessageBoxW(None, text, title, MB_YESNO | MB_ICONQUESTION | MB_TOPMOST) == IDYES


def show_message(text: str, title: str = "Bureau") -> None:
    if sys.platform == "win32":
        import ctypes

        ctypes.windll.user32.MessageBoxW(None, text, title, 0x40 | 0x40000)
    else:
        print(f"{title}: {text}", file=sys.stderr)


# ---- the companion in a worker thread ---------------------------------------------------------
class CompanionThread:
    """Runs one Companion on its own event loop; stop() cancels it and waits."""

    def __init__(self, make: Callable[[], object], on_state: Callable[[str, str], None]) -> None:
        self._make = make
        self._on_state = on_state
        self._thread: threading.Thread | None = None
        self._loop: asyncio.AbstractEventLoop | None = None
        self._task: asyncio.Task | None = None

    def start(self) -> None:
        if self._thread and self._thread.is_alive():
            return
        self._thread = threading.Thread(target=self._main, name="bureau-companion", daemon=True)
        self._thread.start()

    def _main(self) -> None:
        try:
            companion = self._make()
        except Exception as e:      # e.g. a config.toml with a typo
            log.error("couldn't start: %s", e)
            self._on_state("error", str(e)[:80])
            return
        companion.on_state = self._on_state
        self._loop = asyncio.new_event_loop()
        try:
            self._task = self._loop.create_task(companion.run())
            self._loop.run_until_complete(self._task)
        except asyncio.CancelledError:
            pass
        except Exception:
            log.exception("the companion stopped")
            self._on_state("error", "stopped unexpectedly")
        finally:
            self._loop.close()
            self._loop = None

    def stop(self, timeout: float = 10.0) -> None:
        loop, task, thread = self._loop, self._task, self._thread
        if loop and task:
            try:
                loop.call_soon_threadsafe(task.cancel)
            except RuntimeError:     # loop already closed
                pass
        if thread:
            thread.join(timeout)
        self._thread = self._task = None

    @property
    def running(self) -> bool:
        return bool(self._thread and self._thread.is_alive())


# ---- the menu's actions -------------------------------------------------------------------------
class TrayActions:
    """What each menu item does. Everything with a side effect is injected, so tests assert
    on calls instead of opening folders or starting consoles."""

    def __init__(self, runner, quit_cb: Callable[[], None], *, opener=_open_path, spawn=subprocess.Popen,
                 autostart_item=None, ask=ask_yes_no, notify_msg=show_message,
                 config_path: Callable[[], Path] | None = None) -> None:
        self.runner = runner
        self.quit_cb = quit_cb
        self.opener = opener
        self.spawn = spawn
        self.autostart_item = autostart_item
        self.ask = ask
        self.message = notify_msg
        self.config_path = config_path or (lambda: config_dir() / "config.toml")
        self.offer: selfupdate.Offer | None = None

    def open_folder(self) -> None:
        folder = config_dir()
        folder.mkdir(parents=True, exist_ok=True)
        self.opener(folder)

    def edit_config(self) -> None:
        from .config import write_example

        path = write_example(self.config_path())     # creates the example when there is none
        self.opener(path)

    def restart(self) -> None:
        self.runner.stop()
        self.runner.start()

    def pair(self) -> None:
        # An argv list, never a shell.
        if sys.platform == "win32":
            self.spawn(console_command("pair"), creationflags=subprocess.CREATE_NEW_CONSOLE)
        else:
            self.spawn(console_command("pair"))

    def _item(self):
        return self.autostart_item or autostart.for_this_os(tray=True)

    def autostart_on(self) -> bool:
        try:
            return self._item().status().installed
        except Exception:
            return False

    def toggle_autostart(self) -> None:
        item = self._item()
        try:
            item.disable() if self.autostart_on() else item.enable()
        except OSError as e:
            log.warning("autostart change failed: %s", e)

    def update(self) -> bool:
        """Menu item "Update to vX": confirm, then download and install. False when nothing was started."""
        offer = self.offer
        if offer is None:
            return False
        if not selfupdate.can_self_update():
            self.message(f"Bureau {offer.version} is available: {selfupdate.UPDATE_HINT}.")
            return False
        if not selfupdate.can_install_update():
            page = f" ({offer.page})" if offer.page else ""
            self.message(f"Bureau {offer.version} is available{page}. {selfupdate.SIGNING_HINT}.")
            return False
        if not offer.sha256:
            self.message("The installer release has no SHA-256 checksum.")
            return False
        if not self.ask(selfupdate.describe(offer)):
            if self.ask(f"Skip {offer.version} and don't offer it again?"):
                selfupdate.skip_version(offer.version)
                self.offer = None
            return False
        try:
            selfupdate.install(offer)
        except selfupdate.UpdateError as e:
            self.message(f"The update did not install: {e}")
            return False
        self.quit_cb()     # the installer replaces our files: leave first
        return True


# ---- the program --------------------------------------------------------------------------------
def _setup_file_logging(verbose: bool) -> None:
    """Windowed builds have no console: log to a file in the config folder."""
    from logging.handlers import RotatingFileHandler

    folder = config_dir()
    folder.mkdir(parents=True, exist_ok=True)
    handlers: list[logging.Handler] = [RotatingFileHandler(folder / "tray.log", maxBytes=500_000, backupCount=1,
                                                           encoding="utf-8")]
    if sys.stderr is not None:
        handlers.append(logging.StreamHandler())
    logging.basicConfig(level=logging.DEBUG if verbose else logging.INFO, handlers=handlers, force=True,
                        format="%(asctime)s %(levelname)-7s %(name)s: %(message)s", datefmt="%H:%M:%S")
    logging.getLogger("websockets").setLevel(logging.INFO)


def main(host: str | None = None, port: int | None = None, verbose: bool = False) -> int:
    try:
        import pystray
    except ImportError:
        show_message(NO_TRAY) if autostart.frozen() else print(NO_TRAY, file=sys.stderr)
        return 1
    from .app import build_companion
    from .single_instance import ALREADY_RUNNING, InstanceLock

    _setup_file_logging(verbose)
    lock = InstanceLock()
    if not lock.acquire():
        show_message(ALREADY_RUNNING) if autostart.frozen() else print(ALREADY_RUNNING, file=sys.stderr)
        return 1

    def make():
        return build_companion(host, port, no_token_hint="no board token set; use Pair... in the tray menu")

    app = _TrayApp(pystray, make)
    try:
        app.run()
    finally:
        lock.release()
    return 0


def _install_win32_shutdown(icon) -> None:
    """Make pystray's Windows message loop answer WM_CLOSE, Restart Manager, and logoff.

    pystray._win32 returns 0 for unhandled messages instead of calling DefWindowProc, so it
    would otherwise refuse WM_QUERYENDSESSION, ignore WM_CLOSE, and drop WM_SETTEXT.
    """
    handlers = getattr(icon, "_message_handlers", None)
    if not isinstance(handlers, dict):
        return

    def _def_wnd_proc(msg: int):
        def handle(wparam, lparam) -> int:
            hwnd = getattr(icon, "_hwnd", None)
            if not hwnd or sys.platform != "win32":
                return 0
            import ctypes
            from ctypes import wintypes

            user32 = ctypes.WinDLL("user32", use_last_error=True)
            user32.DefWindowProcW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
            user32.DefWindowProcW.restype = ctypes.c_ssize_t
            return int(user32.DefWindowProcW(hwnd, msg, wparam, lparam))
        return handle

    def on_close(_wparam, _lparam) -> int:
        icon.stop()
        return 0

    def on_query_end_session(_wparam, _lparam) -> int:
        return 1

    def on_end_session(wparam, _lparam) -> int:
        if wparam:
            icon.stop()
        return 0

    for msg in (WM_SETTEXT, WM_GETTEXT, WM_GETTEXTLENGTH):
        handlers.setdefault(msg, _def_wnd_proc(msg))
    handlers.setdefault(WM_CLOSE, on_close)
    handlers.setdefault(WM_QUERYENDSESSION, on_query_end_session)
    handlers.setdefault(WM_ENDSESSION, on_end_session)


def _set_win32_window_title(icon, title: str = TRAY_WINDOW_TITLE) -> None:
    """Give the hidden tray window a stable title so the uninstaller can post WM_CLOSE."""
    if sys.platform != "win32":
        return
    hwnd = getattr(icon, "_hwnd", None)
    if not hwnd:
        return
    import ctypes
    from ctypes import wintypes

    user32 = ctypes.WinDLL("user32", use_last_error=True)
    user32.SetWindowTextW.argtypes = [wintypes.HWND, wintypes.LPCWSTR]
    user32.SetWindowTextW.restype = wintypes.BOOL
    user32.SetWindowTextW(hwnd, title)


class _TrayApp:
    def __init__(self, pystray, make, *, initial_update_delay: float = INITIAL_UPDATE_DELAY_S) -> None:
        self.pystray = pystray
        self.state = ("connecting", "")
        self.runner = CompanionThread(make, self.on_state)
        self.actions = TrayActions(self.runner, self.quit)
        self.icon = None
        self._stop_updates = threading.Event()
        self._initial_update_delay = initial_update_delay

    def on_state(self, state: str, detail: str) -> None:
        self.state = (state, detail)
        if self.icon is not None:
            self.icon.icon = make_icon(describe_state(state, detail)[1])
            self.icon.title = tooltip(state, detail)
            self.icon.update_menu()

    def menu(self):
        P, Item = self.pystray, self.pystray.MenuItem
        a = self.actions
        return P.Menu(
            Item(lambda _i: describe_state(*self.state)[0], None, enabled=False),
            Item(lambda _i: f"Update to v{a.offer.version}...", lambda: self._bg(a.update),
                 visible=lambda _i: a.offer is not None),
            P.Menu.SEPARATOR,
            Item("Open config folder", lambda: a.open_folder()),
            Item("Edit config", lambda: a.edit_config()),
            Item("Restart companion", lambda: self._bg(a.restart)),
            Item("Pair...", lambda: a.pair()),
            Item("Start at login", lambda: a.toggle_autostart(), checked=lambda _i: a.autostart_on()),
            P.Menu.SEPARATOR,
            Item(f"Bureau {__version__}", None, enabled=False),
            Item("Quit", lambda: self.quit()),
        )

    @staticmethod
    def _bg(fn) -> None:
        threading.Thread(target=fn, daemon=True).start()   # a dialog or a join must not block the menu

    def quit(self) -> None:
        self._stop_updates.set()
        self.runner.stop()
        if self.icon is not None:
            self.icon.stop()

    def _check_updates(self) -> None:
        cfg = selfupdate.settings()
        if not cfg.companion:
            return
        failures = 0
        stop = getattr(self, "_stop_updates", None)
        if stop is None:
            stop = self._stop_updates = threading.Event()
        initial_delay = getattr(self, "_initial_update_delay", 0.0)
        if initial_delay > 0 and stop.wait(initial_delay):
            return
        while not stop.is_set():
            try:
                offer = selfupdate.check(repo=cfg.repo)
                failures = 0
                if offer and (self.actions.offer is None or self.actions.offer.version != offer.version):
                    self.actions.offer = offer
                    if self.icon is not None:
                        self.icon.update_menu()
                        self.icon.notify(f"Bureau {offer.version} is available. Use the tray menu to update.",
                                         "Bureau update")
            except selfupdate.UpdateError as e:
                failures += 1
                log.debug("update check failed: %s", e)
            except Exception:   # never let one odd failure end the checks for this run
                failures += 1
                log.exception("update check failed")
            stop.wait(selfupdate.next_delay_s(cfg.interval_h, failures))

    def run(self) -> None:
        self.icon = self.pystray.Icon("bureau", make_icon(describe_state(*self.state)[1]),
                                      tooltip(*self.state), self.menu())
        _install_win32_shutdown(self.icon)

        def setup(icon) -> None:
            _set_win32_window_title(icon)
            icon.visible = True
            self.runner.start()
            threading.Thread(target=self._check_updates, daemon=True, name="bureau-update-check").start()

        self.icon.run(setup)
        self._stop_updates.set()
        self.runner.stop()
