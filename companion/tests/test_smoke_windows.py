"""Real (unmocked) smoke tests for the Windows code paths. Run on CI's Windows runner,
skipped everywhere else. See conftest.py for the markers and shared checks."""

from __future__ import annotations

import asyncio
import os
import shutil
import sys
from pathlib import Path

import pytest

from conftest import SAMPLE_STATUS, check_hook_result, check_stats

pytestmark = pytest.mark.windows_only


def test_windows_providers_load_and_read():
    from bureau import providers
    from bureau.providers.windows import WindowsMedia, WindowsShortcuts

    p = providers.load()
    assert p.os_name == "windows"
    assert isinstance(p.media, WindowsMedia) and isinstance(p.shortcuts, WindowsShortcuts)
    assert {"stats.cpu", "stats.ram", "stats.disk", "stats.net"} <= p.capabilities
    merged: dict = {}
    for s in p.stats:
        merged.update(s.read())
    check_stats(merged)
    # NvidiaGpu: no NVIDIA card on CI -> no capability and no section (hidden, never zero).
    if "stats.gpu" not in p.capabilities:
        assert "gpu" not in merged


async def test_windows_media_without_a_session_is_graceful():
    """Built and read with or without the winrt extra and with or without a playing app:
    never raises, and with nothing playing says so (no made-up track)."""
    from bureau.providers.windows import WindowsMedia

    media = WindowsMedia()
    np = await asyncio.wait_for(media.now_playing(), 20)
    assert isinstance(np.playing, bool)
    if not np.playing and not np.title:
        assert np.to_payload() == {"playing": False}
    art = await asyncio.wait_for(media.artwork(), 20)
    assert art is None or isinstance(art, bytes)


async def test_windows_media_gsmtc_for_real():
    """With the windows-media extra (CI installs it): the real GSMTC manager is reached."""
    pytest.importorskip("winrt.windows.media.control")
    from bureau.providers.base import ActionError
    from bureau.providers.windows import WindowsMedia

    media = WindowsMedia()
    assert media.capabilities == {"media"}
    np = await asyncio.wait_for(media.now_playing(), 20)
    assert isinstance(np.playing, bool)
    session = await asyncio.wait_for(media._session(), 20)
    if session is None:                       # the usual case on a headless runner
        assert np.playing is False and np.title is None
        with pytest.raises(ActionError):
            await media.control("play_pause")


def test_autostart_run_key_round_trip_in_a_scratch_key():
    """enable -> status -> disable through the real winreg, under a scratch HKCU key
    (never the real ...\\Run key, so nothing starts at the runner's next login)."""
    import winreg

    from bureau import autostart

    key = rf"Software\BureauCITest-{os.getpid()}\Run"
    reg = autostart.WinRunKey(key=key, name="BureauCITest")
    item = autostart.WindowsRun(registry=reg)
    try:
        assert not item.status().installed
        item.enable()
        assert item.status().installed
        value = reg.get()
        assert value == item.value()
        assert value.endswith(" -m bureau run")
        exe = value[1:value.index('"', 1)] if value.startswith('"') else value.split(" ")[0]
        assert Path(exe).is_file(), value
        assert item.disable().startswith("removed")
        assert not item.status().installed
        assert item.disable() == "autostart was already off"
    finally:
        reg.delete()
        for sub in (key, key.rsplit("\\", 1)[0]):
            try:
                winreg.DeleteKey(winreg.HKEY_CURRENT_USER, sub)
            except OSError:
                pass


# ---- claude-setup's hook command through the shells on the runner ---------------------------
def git_bash() -> str | None:
    from bureau.claude_hook import git_bash as shipped

    return shipped()


def _hook_command() -> str:
    from bureau import claude_setup

    return claude_setup.commands()[0]


def test_hook_command_is_the_windows_form():
    from bureau import claude_setup

    cmd = _hook_command()
    assert "\\" not in cmd and cmd.endswith(" -m bureau claude-hook")
    # A plain path is left unquoted so PowerShell can run it too.
    assert claude_setup.windows_needs_git_bash(cmd) == (not claude_setup.WINDOWS_PLAIN_PATH.fullmatch(
        sys.executable.replace("\\", "/")))


def test_hook_command_through_git_bash(run_in_shell):
    """What Claude Code does on Windows when Git Bash is installed: bash -c "<command>"."""
    bash = git_bash()
    if bash is None:
        pytest.skip("Git Bash not found on this runner")
    check_hook_result(*run_in_shell([bash, "-c", _hook_command()]))


def test_statusline_command_through_git_bash(run_in_shell):
    from bureau import claude_setup

    bash = git_bash()
    if bash is None:
        pytest.skip("Git Bash not found on this runner")
    done, events = run_in_shell([bash, "-c", claude_setup.commands()[1]], SAMPLE_STATUS)
    assert done.returncode == 0, done.stderr
    assert done.stdout.decode("utf-8").strip() == "Opus · 5h 42%"
    assert [e["event"] for e in events] == ["StatusLine"]


def test_statusline_then_runs_the_users_command(run_in_shell):
    """`--then` (claude_hook._run_then) picks bash with shutil.which("bash"), which on a
    machine with WSL can be C:\\Windows\\System32\\bash.exe rather than Git Bash."""
    from bureau import claude_setup

    bash = git_bash()
    if bash is None:
        pytest.skip("Git Bash not found on this runner")
    cmd = claude_setup.commands()[1] + " --then 'echo mine'"
    done, _ = run_in_shell([bash, "-c", cmd], SAMPLE_STATUS)
    assert done.stdout.replace(b"\r\n", b"\n") == b"mine\n", (
        f"stdout={done.stdout!r}; shutil.which('bash')={shutil.which('bash')!r}")


def _powershells() -> list:
    return [pytest.param(name, id=name) for name in ("powershell", "pwsh")]


def _ps(name: str) -> str:
    exe = shutil.which(name)
    if exe is None:
        pytest.skip(f"{name} not on this runner")
    return exe


@pytest.mark.parametrize("ps", _powershells())
def test_hook_command_through_powershell(run_in_shell, ps):
    """Claude Code falls back to PowerShell without Git Bash; the plain-path form must run there."""
    from bureau import claude_setup

    if claude_setup.windows_needs_git_bash(_hook_command()):
        pytest.skip("this interpreter path needs quoting; setup warns that Git Bash is required")
    check_hook_result(*run_in_shell([_ps(ps), "-NoProfile", "-NonInteractive", "-Command", _hook_command()]))


# The call-operator form is informational only (we ship the plain-path form).
@pytest.mark.parametrize("ps", _powershells())
@pytest.mark.xfail(strict=False, reason="evidence for the proposed PowerShell fix (call operator)")
def test_call_operator_form_through_powershell(run_in_shell, ps):
    check_hook_result(*run_in_shell([_ps(ps), "-NoProfile", "-NonInteractive", "-Command",
                                     "& " + _hook_command()]))


def test_unquoted_form_through_bash_and_powershell(run_in_shell):
    exe = sys.executable.replace("\\", "/")
    if any(c in exe for c in " \t'\"&()$`;|<>{}[]@#"):
        pytest.skip("this interpreter path needs quoting")
    cmd = f"{exe} -m bureau claude-hook"
    shells = [[b, "-c", cmd] for b in [git_bash()] if b]
    shells += [[e, "-NoProfile", "-NonInteractive", "-Command", cmd]
               for e in (shutil.which("powershell"), shutil.which("pwsh")) if e]
    assert shells
    for argv in shells:
        for f in run_in_shell.spool.glob("*.json"):
            f.unlink()
        check_hook_result(*run_in_shell(argv))


def test_windows_tray_responds_to_wm_close_and_queryendsession():
    pystray = pytest.importorskip("pystray")
    import ctypes
    from ctypes import wintypes

    from bureau import tray

    u = ctypes.WinDLL("user32", use_last_error=True)
    u.FindWindowW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR]
    u.FindWindowW.restype = wintypes.HWND
    u.SendMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
    u.SendMessageW.restype = ctypes.c_ssize_t
    u.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
    u.PostMessageW.restype = wintypes.BOOL

    title = f"{tray.TRAY_WINDOW_TITLE}Test-{os.getpid()}"
    icon = pystray.Icon("bureau-smoke", tray.make_icon("#2fb344", 32), "Bureau smoke")
    tray._install_win32_shutdown(icon)
    observed = {}

    def setup(ic):
        tray._set_win32_window_title(ic, title)
        hwnd = u.FindWindowW(None, title)
        observed["found"] = bool(hwnd and hwnd == ic._hwnd)
        observed["query_end"] = int(u.SendMessageW(hwnd, tray.WM_QUERYENDSESSION, 0, 0))
        u.PostMessageW(hwnd, tray.WM_CLOSE, 0, 0)

    icon.run(setup)
    assert observed == {"found": True, "query_end": 1}
