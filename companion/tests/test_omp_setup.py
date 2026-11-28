"""`bureau omp-setup`: omp sessions on the board's Claude Code page."""

import hashlib

from bureau import claude_hook, omp_setup
from bureau.providers.common.claude import ClaudeConfig, ClaudeTracker

T0 = 1_800_000_000.0


def omp_event(event, tool=None, session="0198c4e2-7f1a-7c3e-9a41-5b2d8e6f0a13", cwd=r"C:\Users\me\Projects\Bureau"):
    """What the extension pipes into `bureau claude-hook` (omp_setup.TEMPLATE)."""
    ev = {"hook_event_name": event, "session_id": hashlib.sha256(session.encode()).hexdigest(),
          "cwd": cwd, "agent": "omp"}
    if tool:
        ev["tool_name"] = tool
    return ev


def test_an_omp_session_goes_working_question_working_waiting(tmp_path):
    spool = tmp_path / "spool"
    t = ClaudeTracker(ClaudeConfig(True, spool), clock=lambda: T0)
    t.start()

    def step(n, event, tool=None, notification=None):
        ev = omp_event(event, tool)
        if notification:
            ev["notification_type"] = notification
        claude_hook.write_event(claude_hook.hook_event(ev, T0 + n), spool)
        t.drain(T0 + n)
        rows = t.payload(T0 + n)["sessions"]
        return rows[0]["state"] if rows else None

    assert step(0, "SessionStart") is None                     # nothing to show before a turn
    assert step(1, "UserPromptSubmit") == "working"
    assert step(2, "PermissionRequest", "AskUserQuestion") == "question"
    assert step(30, "PostToolUse", "ask") == "working"
    # The turn ends: the open session waits for you (it doesn't go "done" and vanish).
    assert step(40, "Notification", notification="idle_prompt") == "input"
    row = t.payload(T0 + 40)["sessions"][0]
    assert (row["agent"], row["project"]) == ("omp", "Bureau")
    # Its heartbeat (the last state again, every few minutes) keeps it past the 30-minute
    # cut-off, and brings it back to a companion that restarted and forgot it.
    for n in range(1, 10):
        step(40 + n * 300, "Notification", notification="idle_prompt")
    assert t.payload(T0 + 40 + 9 * 300)["sessions"][0]["state"] == "input"
    fresh = ClaudeTracker(ClaudeConfig(True, spool), clock=lambda: T0)
    claude_hook.write_event(claude_hook.hook_event(dict(omp_event("Notification"), notification_type="idle_prompt"),
                                                   T0 + 3000), spool)
    fresh.drain(T0 + 3000)
    assert fresh.payload(T0 + 3000)["sessions"][0]["state"] == "input"
    step(50, "SessionEnd")
    assert t.payload(T0 + 50)["sessions"] == []


def test_setup_writes_removes_and_leaves_other_files_alone(tmp_path, capsys):
    ext, spool = tmp_path / "extensions", tmp_path / "spool"
    assert omp_setup.main(directory=ext, spool=spool) == 0                       # dry run
    assert not (ext / "bureau.ts").exists() and not spool.exists()
    assert omp_setup.main(write=True, directory=ext, spool=spool) == 0
    assert (ext / "bureau.ts").is_file()
    assert spool.is_dir()        # without it `claude-hook` drops every event (omp set up before Claude)
    assert omp_setup.main(write=True, directory=ext, spool=spool) == 0
    assert "already installed" in capsys.readouterr().out
    assert omp_setup.main(undo=True, write=True, directory=ext, spool=spool) == 0
    assert not (ext / "bureau.ts").exists()

    (ext / "bureau.ts").write_text("// someone else's extension\n", encoding="utf-8")
    assert omp_setup.main(write=True, directory=ext, spool=spool) == 1
    assert omp_setup.main(undo=True, write=True, directory=ext, spool=spool) == 1
    assert (ext / "bureau.ts").read_text(encoding="utf-8") == "// someone else's extension\n"
