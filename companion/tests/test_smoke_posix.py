"""Real (unmocked) smoke tests for macOS and Linux: claude-setup's commands through /bin/sh
(what Claude Code runs them with), and the systemd user unit on Linux."""

from __future__ import annotations

import shlex
import sys

import pytest

from conftest import SAMPLE_STATUS, check_hook_result, check_stats


@pytest.mark.posix_only
def test_hook_command_through_sh(run_in_shell):
    from bureau import claude_setup

    hook_cmd, _ = claude_setup.commands()
    assert shlex.split(hook_cmd) == [sys.executable, "-P", "-m", "bureau", "claude-hook"]
    check_hook_result(*run_in_shell(["/bin/sh", "-c", hook_cmd]))


@pytest.mark.posix_only
def test_hook_command_with_an_awkward_interpreter_path(run_in_shell, tmp_path):
    """A venv under a path with a space and a quote still runs through sh -c."""
    from bureau import claude_setup

    odd = tmp_path / "my venv's bin"
    odd.mkdir()
    # A wrapper, not a symlink: a symlinked venv python would lose its venv (pyvenv.cfg).
    wrapper = odd / "python"
    wrapper.write_text(f'#!/bin/sh\nexec {shlex.quote(sys.executable)} "$@"\n', encoding="utf-8")
    wrapper.chmod(0o755)
    hook_cmd, _ = claude_setup.commands(str(wrapper))
    assert shlex.split(hook_cmd)[0] == str(wrapper)
    check_hook_result(*run_in_shell(["/bin/sh", "-c", hook_cmd]))


@pytest.mark.posix_only
def test_statusline_command_through_sh(run_in_shell):
    from bureau import claude_setup

    _, status_cmd = claude_setup.commands()
    done, events = run_in_shell(["/bin/sh", "-c", status_cmd], SAMPLE_STATUS)
    assert done.returncode == 0, done.stderr
    assert done.stdout.decode("utf-8").strip() == "Opus · 5h 42%"
    assert [e["event"] for e in events] == ["StatusLine"]
    # ...and wrapping the user's own status line, as claude-setup does when there is one.
    wrapped = f"{status_cmd} --then {shlex.quote('echo mine')}"
    done, _ = run_in_shell(["/bin/sh", "-c", wrapped], SAMPLE_STATUS)
    assert done.stdout == b"mine\n"


@pytest.mark.linux_only
def test_linux_providers_load_and_read():
    from bureau import providers

    p = providers.load()
    assert p.os_name == "linux"
    merged: dict = {}
    for s in p.stats:
        merged.update(s.read())
    check_stats(merged)


@pytest.mark.linux_only
def test_systemd_unit_written_to_a_temp_dir(tmp_path):
    """The real unit writer into a temp XDG config dir; systemctl is not run."""
    from bureau import autostart

    calls = []
    unit = autostart.SystemdUser(config_home=tmp_path, run=lambda cmd: calls.append(cmd) or 0)
    unit.enable()
    path = tmp_path / "systemd" / "user" / "bureau.service"
    assert unit.path == path and path.is_file()
    text = path.read_text(encoding="utf-8")
    exec_line = next(line for line in text.splitlines() if line.startswith("ExecStart="))
    assert shlex.split(exec_line[len("ExecStart="):]) == [sys.executable, "-m", "bureau", "run"]
    assert "[Install]" in text and "WantedBy=default.target" in text
    assert all(c[:2] == ["systemctl", "--user"] for c in calls)
    assert unit.status().installed
    unit.disable()
    assert not path.exists()
