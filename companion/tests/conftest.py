"""OS markers for the smoke tests that run for real on CI's Windows / macOS / Linux runners.

    @pytest.mark.windows_only   runs on Windows, skipped elsewhere
    @pytest.mark.macos_only     runs on macOS, skipped elsewhere
    @pytest.mark.linux_only     runs on Linux, skipped elsewhere
    @pytest.mark.posix_only     runs on macOS and Linux, skipped on Windows

Everything else in tests/ is OS-independent (mocked) and runs everywhere.
"""

from __future__ import annotations

import json
import math
import os
import subprocess
import sys
from pathlib import Path

import pytest

_OS_MARKERS = {
    "windows_only": (sys.platform == "win32", "Windows only"),
    "macos_only": (sys.platform == "darwin", "macOS only"),
    "linux_only": (sys.platform.startswith("linux"), "Linux only"),
    "posix_only": (os.name == "posix", "macOS / Linux only"),
}


@pytest.fixture(autouse=True)
def _own_config_dir(tmp_path_factory, monkeypatch):
    """Every test gets its own empty config folder: nothing a test does (pairing forgets or saves
    the board's certificate, state files, the diag report) may touch the real one. The OS keychain
    is kept away the same way, in pytest_configure."""
    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path_factory.mktemp("config")))


def pytest_configure(config):
    for name, (_, why) in _OS_MARKERS.items():
        config.addinivalue_line("markers", f"{name}: real smoke test, {why}")
    # keyring's null backend for the whole run (reads find nothing, writes go nowhere), set before
    # any test can make keyring pick and cache the real OS keychain.
    import keyring
    import keyring.backends.null

    keyring.set_keyring(keyring.backends.null.Keyring())


def pytest_collection_modifyitems(config, items):
    for item in items:
        for name, (here, why) in _OS_MARKERS.items():
            if item.get_closest_marker(name) and not here:
                item.add_marker(pytest.mark.skip(reason=why))


# ---- every payload made in a test follows the protocol ---------------------------------------
# (integration, method, message type): what each one produces is checked with the mock
# board's check for that type (bureau.tools.mock_board.CHECKS), the same checks the example
# messages in protocol/fixtures/ pass. So a test that makes a real payload, with whatever
# canned input it uses, is also a test that the board would take it.
_PRODUCERS = (
    ("bureau.providers.common.transit_stm", "StmTransit", "read", "transit"),
    ("bureau.providers.common.github", "Github", "read", "github"),
    ("bureau.providers.common.countdowns", "Countdowns", "read", "countdowns"),
    ("bureau.providers.common.uptime", "Uptime", "read", "uptime"),
    ("bureau.providers.common.lights", "Lights", "payload", "lights"),
    ("bureau.providers.common.claude", "ClaudeTracker", "payload", "claude"),
    ("bureau.app", "Companion", "config_payload", "config"),
    ("bureau.feeds", "StatsFeed", "read", "stats"),
    ("bureau.feeds", "MediaFeed", "read", "media"),
)


@pytest.fixture(autouse=True)
def payloads_follow_the_protocol(monkeypatch):
    import inspect
    import functools
    import importlib

    from bureau.tools.mock_board import CHECKS

    problems: list[str] = []

    def note(kind: str, payload) -> None:
        if isinstance(payload, dict):
            problems.extend(f"{kind}: {p} in {json.dumps(payload, default=str)[:300]}" for p in CHECKS[kind](payload))

    for module, cls_name, method, kind in _PRODUCERS:
        cls = getattr(importlib.import_module(module), cls_name)
        real = getattr(cls, method)
        if inspect.iscoroutinefunction(real):
            @functools.wraps(real)
            async def watched(*args, _real=real, _kind=kind, **kwargs):
                payload = await _real(*args, **kwargs)
                note(_kind, payload)
                return payload
        else:
            @functools.wraps(real)
            def watched(*args, _real=real, _kind=kind, **kwargs):
                payload = _real(*args, **kwargs)
                note(_kind, payload)
                return payload
        monkeypatch.setattr(cls, method, watched)
    yield
    assert not problems, "a payload the board would not take as PROTOCOL.md describes it:\n" + "\n".join(problems[:5])


# ---- shared checks ----------------------------------------------------------------------------
def _num_or_none(v, low, high):
    if v is None:
        return True
    return (isinstance(v, (int, float)) and not isinstance(v, bool) and math.isfinite(v)
            and low <= v <= high)


def check_stats(sections: dict) -> None:
    """A real `stats` read: every value is a sane number or None (never a crash, never junk)."""
    assert set(sections) >= {"cpu", "ram", "disk", "net"}, sections
    assert _num_or_none(sections["cpu"]["load"], 0, 100)
    assert _num_or_none(sections["cpu"]["temp"], 1, 150)
    ram, disk, net = sections["ram"], sections["disk"], sections["net"]
    assert _num_or_none(ram["total_mb"], 1, 2**24) and _num_or_none(ram["used_mb"], 0, 2**24)
    if ram["total_mb"] is not None and ram["used_mb"] is not None:
        assert ram["used_mb"] <= ram["total_mb"]
    assert _num_or_none(disk["total_gb"], 0.1, 2**20) and _num_or_none(disk["used_gb"], 0, 2**20)
    assert _num_or_none(net["up_kbps"], 0, 1e8) and _num_or_none(net["down_kbps"], 0, 1e8)
    if "gpu" in sections:
        gpu = sections["gpu"]
        assert _num_or_none(gpu["load"], 0, 100)
        assert _num_or_none(gpu["temp"], 1, 150)
        assert _num_or_none(gpu["vram_used_mb"], 0, 2**24)
        assert _num_or_none(gpu["vram_total_mb"], 1, 2**24)


# A PermissionRequest as Claude Code sends it, with fields the hook must never copy.
SAMPLE_HOOK = {
    "hook_event_name": "PermissionRequest",
    "session_id": "3f2a91c0-1111-2222-3333-444455556666",
    "cwd": "/home/someone/projects/bureau",
    "tool_name": "Bash",
    "tool_input": {"command": "rm -rf secret-thing"},
    "transcript_path": "/home/someone/.claude/projects/x.jsonl",
}

SAMPLE_STATUS = {
    "session_id": "3f2a91c0-1111-2222-3333-444455556666",
    "model": {"display_name": "Opus"},
    "rate_limits": {"five_hour": {"used_percentage": 42, "resets_at": 1764007200}},
}


@pytest.fixture
def run_in_shell(tmp_path):
    """run_in_shell(argv, payload) -> (CompletedProcess, [spool events]).

    argv is the shell invocation ending with the command string (e.g. ["sh", "-c", cmd]).
    The spool lives in tmp_path (BUREAU_CONFIG_DIR), so nothing touches the real one."""
    spool = tmp_path / "claude-spool"
    spool.mkdir()
    env = dict(os.environ, BUREAU_CONFIG_DIR=str(tmp_path))

    def run(argv: list[str], payload: dict = SAMPLE_HOOK):
        done = subprocess.run(argv, input=json.dumps(payload).encode(), capture_output=True,
                              env=env, timeout=60, cwd=tmp_path)
        events = [json.loads(p.read_text(encoding="utf-8")) for p in sorted(spool.glob("*.json"))]
        return done, events

    run.spool = spool  # type: ignore[attr-defined]
    return run


def check_hook_result(done: subprocess.CompletedProcess, events: list[dict]) -> None:
    """The hook exited 0, printed nothing, and wrote one whitelisted event."""
    detail = f"rc={done.returncode} stdout={done.stdout!r} stderr={done.stderr!r}"
    assert done.returncode == 0, detail
    assert done.stdout == b"", detail
    assert len(events) == 1, detail
    ev = events[0]
    assert ev["event"] == "PermissionRequest" and ev["session"] == "3f2a91c0"
    assert ev["project"] == "bureau" and ev["tool"] == "Bash"
    assert "rm -rf" not in json.dumps(ev) and "transcript" not in json.dumps(ev)


def free_port() -> int:
    import socket

    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


REPO_COMPANION = Path(__file__).resolve().parent.parent


@pytest.fixture(autouse=True)
def no_real_github_token(monkeypatch):
    """The self-updater reads the GitHub token from the keychain; tests never see the real one."""
    from bureau import selfupdate

    monkeypatch.setattr(selfupdate, "_github_token", lambda: "")
