"""Real (unmocked) smoke tests for the macOS code paths. Run on CI's macOS runner
(main only, see ci.yml), skipped everywhere else."""

from __future__ import annotations

import asyncio
import plistlib
import shutil
import subprocess
import sys
import time

import pytest

from conftest import check_stats

pytestmark = pytest.mark.macos_only


def test_macos_providers_load_and_read():
    from bureau import providers
    from bureau.providers.macos import MacMedia, MacShortcuts
    from bureau.providers.macos.gpu import AppleGpu

    p = providers.load()
    assert p.os_name == "macos"
    assert isinstance(p.media, MacMedia) and isinstance(p.shortcuts, MacShortcuts)
    merged: dict = {}
    for s in p.stats:
        merged.update(s.read())
    check_stats(merged)
    assert any(isinstance(s, AppleGpu) for s in p.stats)


def test_apple_gpu_reads_a_number_or_none():
    """ioreg for real: a load 0-100, or None (a VM's GPU may report no utilisation)."""
    from bureau.providers.macos.gpu import AppleGpu

    gpu = AppleGpu()
    section = gpu.read()["gpu"]
    load = section["load"]
    assert load is None or (isinstance(load, float) and 0 <= load <= 100)
    assert section["temp"] is None and section["vram_total_mb"] is None
    # The capability is only claimed when a read works: never a GPU tile stuck at "—".
    assert ("stats.gpu" in gpu.capabilities) == gpu._works


async def test_osascript_timeout_kills_a_hung_script():
    from bureau.providers.macos import _osascript

    t0 = time.monotonic()
    with pytest.raises(asyncio.TimeoutError):
        await _osascript("delay 30", timeout=1.0)
    assert time.monotonic() - t0 < 5


async def test_media_with_no_player_running_is_quick_and_empty():
    """No Spotify / Music running (or installed) on the runner: playing false, no track,
    within the per-call 5 s limit (two players + the volume read)."""
    from bureau.providers.macos import OSASCRIPT_TIMEOUT_S, MacMedia
    from bureau.tools.mock_board import check_media

    media = MacMedia()
    t0 = time.monotonic()
    np = await asyncio.wait_for(media.now_playing(), 3 * OSASCRIPT_TIMEOUT_S + 5)
    elapsed = time.monotonic() - t0
    assert elapsed < 3 * OSASCRIPT_TIMEOUT_S + 2, elapsed
    assert np.playing is False and np.title is None
    payload = np.to_payload()
    assert check_media(payload) == [], payload
    assert np.volume is None or 0 <= np.volume <= 100
    assert await media.artwork() is None          # no player was seen


def test_launch_agent_written_to_a_temp_home(tmp_path):
    """The real plist writer into a temp ~/Library/LaunchAgents; launchctl is not run."""
    from bureau import autostart

    calls = []
    agent = autostart.MacLaunchAgent(home=tmp_path, run=lambda cmd: calls.append(cmd) or 0,
                                     uid=501, log_dir=tmp_path / "logs")
    agent.enable()
    assert agent.path == tmp_path / "Library" / "LaunchAgents" / "com.bureau.companion.plist"
    if shutil.which("plutil"):
        lint = subprocess.run(["plutil", "-lint", str(agent.path)], capture_output=True, text=True)
        assert lint.returncode == 0, lint.stdout + lint.stderr
    with agent.path.open("rb") as f:
        plist = plistlib.load(f)
    assert plist["ProgramArguments"] == [sys.executable, "-m", "bureau", "run"]
    assert plist["RunAtLoad"] is True and plist["Label"] == "com.bureau.companion"
    assert all(c[0] == "launchctl" for c in calls)
    assert agent.status().installed
    agent.disable()
    assert not agent.path.exists()
