"""The installed entry points as separate processes, on every OS in CI: `bureau-mock-board`
and `bureau run` with a temp config, talking over a real socket for a few seconds."""

from __future__ import annotations

import json
import os
import subprocess
import sys
import time

from conftest import free_port

RUN_S = 5.0


def _stop(proc: subprocess.Popen) -> str:
    proc.terminate()
    try:
        out, _ = proc.communicate(timeout=10)
    except subprocess.TimeoutExpired:
        proc.kill()
        out, _ = proc.communicate()
    return out.decode("utf-8", errors="replace")


def test_companion_process_against_mock_board_process(tmp_path):
    port = free_port()
    env = dict(os.environ, BUREAU_CONFIG_DIR=str(tmp_path), BUREAU_TOKEN="smoke-token",
               PYTHONUNBUFFERED="1", PYTHONIOENCODING="utf-8")
    (tmp_path / "config.toml").write_text(
        '[board]\nhost = "127.0.0.1"\nport = %d\n\n'
        '[[shortcuts]]\nid = "gh"\nlabel = "GitHub"\nkind = "url"\ntarget = "https://github.com"\n' % port,
        encoding="utf-8")
    if os.name == "posix":
        (tmp_path / "config.toml").chmod(0o600)

    board = subprocess.Popen(
        [sys.executable, "-m", "bureau.tools.mock_board", "--port", str(port), "--token", "smoke-token", "--diag"],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env)
    companion = None
    try:
        time.sleep(1.5)                              # let the board listen
        assert board.poll() is None, _stop(board)
        companion = subprocess.Popen([sys.executable, "-m", "bureau", "run"],
                                     stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env)
        deadline = time.monotonic() + RUN_S
        diag = tmp_path / "board-diag.json"
        while time.monotonic() < deadline and companion.poll() is None:
            time.sleep(0.25)
        assert companion.poll() is None, "companion exited early:\n" + _stop(companion)
    finally:
        comp_out = _stop(companion) if companion else ""
        board_out = _stop(board)

    detail = f"\n--- board ---\n{board_out}\n--- companion ---\n{comp_out}"
    assert "hello from" in board_out, detail
    assert "stats.cpu" in board_out, detail                 # the capabilities line
    assert board_out.count("stats ") >= 3, detail           # ~1 per second
    assert "config " in board_out and '"gh"' in board_out, detail
    assert "PROTOCOL VIOLATION" not in board_out, detail
    assert "smoke-token" not in comp_out, detail            # the token never reaches a log
    saved = json.loads(diag.read_text(encoding="utf-8"))    # the board's diag, kept for board-info
    assert saved["firmware"] == "mock" and saved["lv_objects"] == 1075
