"""Claude Code integration: hook/status-line writers, settings merge, tracker, end to end."""

import asyncio
import io
import json
import os
import sys

import pytest
import websockets

from bureau import claude_hook, claude_setup, config, providers
from bureau.app import Companion
from bureau.config import Config
from bureau.providers.common.claude import (DONE_TTL_S, MAX_PER_TICK, ClaudeConfig,
                                            ClaudeTracker)
from bureau.tools.mock_board import MockBoard, check_claude

T0 = 1_800_000_000.0
SID = "3f2a91c0-aaaa-bbbb-cccc-ddddeeeeffff"


def hook_json(event, sid=SID, **extra):
    return {"session_id": sid, "transcript_path": "/home/u/.claude/projects/x/t.jsonl",
            "cwd": "/home/u/code/bureau", "permission_mode": "default",
            "hook_event_name": event, **extra}


def run_hook(spool, obj, now=T0):
    raw = obj if isinstance(obj, bytes) else json.dumps(obj).encode()
    return claude_hook.hook_main(io.BytesIO(raw), spool, clock=lambda: now, chain=lambda: [])


def spool_files(spool):
    return sorted(p for p in spool.iterdir() if p.suffix == ".json")


@pytest.fixture
def spool(tmp_path):
    d = tmp_path / "spool"
    d.mkdir()
    return d


def tracker(spool):
    return ClaudeTracker(ClaudeConfig(True, spool), clock=lambda: T0)


# ---- hook writer --------------------------------------------------------------
def test_hook_writes_whitelisted_fields_only(spool):
    obj = hook_json("PermissionRequest", tool_name="Bash",
                    tool_input={"command": "curl SECRET-ARG"}, prompt="SECRET-PROMPT",
                    last_assistant_message="SECRET-MSG", message="SECRET-NOTE")
    assert run_hook(spool, obj) == 0
    [f] = spool_files(spool)
    text = f.read_text(encoding="utf-8")
    assert "SECRET" not in text and "transcript" not in text and "/home/u" not in text
    ev = json.loads(text)
    assert ev == {"v": 1, "ts": T0, "event": "PermissionRequest", "session": "3f2a91c0",
                  "project": "bureau", "tool": "Bash"}
    if os.name == "posix":
        assert f.stat().st_mode & 0o077 == 0


def test_user_prompt_text_is_never_written(spool):
    run_hook(spool, hook_json("UserPromptSubmit", prompt="my SECRET plan"))
    [f] = spool_files(spool)
    assert set(json.loads(f.read_text())) == {"v", "ts", "event", "session", "project"}
    assert "SECRET" not in f.read_text()


@pytest.mark.parametrize("raw", [b"", b"not json", b"[1,2]", b'{"hook_event_name":"Stop"}',
                                 json.dumps(hook_json("Stop", sid="not-hex!")).encode(),
                                 json.dumps(hook_json("PreToolUse")).encode(),
                                 b"\xff\xfe garbage"])
def test_bad_hook_input_writes_nothing(spool, raw):
    assert run_hook(spool, raw) == 0
    assert spool_files(spool) == []


def test_hook_without_spool_dir_does_nothing(tmp_path):
    missing = tmp_path / "nope"
    assert run_hook(missing, hook_json("Stop")) == 0
    assert not missing.exists()


def test_huge_hook_input_is_drained_and_dropped(spool, monkeypatch):
    monkeypatch.setattr(claude_hook, "MAX_STDIN_BYTES", 1000)
    obj = hook_json("PostToolUse", tool_name="Read", tool_response="x" * 5000)
    assert run_hook(spool, obj) == 0
    assert spool_files(spool) == []


def test_project_and_tool_are_clipped_utf8_safe(spool):
    run_hook(spool, hook_json("PermissionRequest", cwd="C:\\Users\\me\\" + "é" * 40 + "\\",
                              tool_name="mcp__github__create_pull_request_review"))
    ev = json.loads(spool_files(spool)[0].read_text(encoding="utf-8"))
    assert ev["project"] == "é" * 15 and len(ev["project"].encode()) <= 31
    assert len(ev["tool"].encode()) <= 23


def test_cli_hook_prints_nothing(spool, monkeypatch, capsys):
    from bureau import __main__ as cli

    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(spool.parent))
    (spool.parent / "claude-spool").mkdir()
    monkeypatch.setattr(sys, "stdin", io.TextIOWrapper(io.BytesIO(json.dumps(hook_json("Stop")).encode())))
    with pytest.raises(SystemExit) as e:
        cli.main(["claude-hook"])
    assert e.value.code == 0
    out = capsys.readouterr()
    assert out.out == "" and out.err == ""
    assert len(spool_files(spool.parent / "claude-spool")) == 1


# ---- status line ------------------------------------------------------------
STATUS = {"session_id": SID, "cwd": "/x/bureau", "model": {"id": "claude-opus", "display_name": "Opus"},
          "rate_limits": {"five_hour": {"used_percentage": 42.4, "resets_at": T0 + 7200},
                          "seven_day": {"used_percentage": 18, "resets_at": T0 + 401000}}}


def run_status(spool, obj, argv=()):
    out = io.BytesIO()
    code = claude_hook.statusline_main(list(argv), io.BytesIO(json.dumps(obj).encode()), out, spool,
                                       clock=lambda: T0)
    return code, out.getvalue().decode()


def test_statusline_records_usage_and_prints_default(spool):
    code, out = run_status(spool, STATUS)
    assert code == 0 and out == "Opus · 5h 42% · 7d 18%\n"
    ev = json.loads(spool_files(spool)[0].read_text())
    assert ev["event"] == "StatusLine" and ev["session"] == "3f2a91c0"
    assert ev["rate_limits"] == {"five_hour": {"pct": 42.4, "resets_at": T0 + 7200},
                                 "seven_day": {"pct": 18.0, "resets_at": T0 + 401000}}


def test_statusline_without_rate_limits_writes_nothing(spool):
    obj = {k: v for k, v in STATUS.items() if k != "rate_limits"}
    assert run_status(spool, obj) == (0, "Opus\n")
    assert spool_files(spool) == []
    obj["rate_limits"] = {"seven_day": {"used_percentage": 5, "resets_at": T0 + 10}}
    assert run_status(spool, obj) == (0, "Opus · 7d 5%\n")
    assert "five_hour" not in json.loads(spool_files(spool)[0].read_text())["rate_limits"]


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX shell")
def test_statusline_then_relays_users_command(spool):
    import shlex

    script = "import json,sys; print('mine:', json.load(sys.stdin)['model']['display_name'])"
    cmd = f"{shlex.quote(sys.executable)} -c {shlex.quote(script)}"
    code, out = run_status(spool, STATUS, ["--then", cmd])
    assert code == 0 and out == "mine: Opus\n"
    assert len(spool_files(spool)) == 1


def test_statusline_garbage_still_prints(spool):
    out = io.BytesIO()
    assert claude_hook.statusline_main([], io.BytesIO(b"{oops"), out, spool) == 0
    assert out.getvalue() == "Claude\n".encode()


# ---- claude-setup -------------------------------------------------------------
HOOK, STAT = claude_setup.commands("/opt/py/bin/python", windows=False)


def test_setup_fresh_file():
    new, _ = claude_setup.merge({}, HOOK, STAT)
    assert new == claude_setup.snippet(HOOK, STAT)
    assert HOOK == "/opt/py/bin/python -P -m bureau claude-hook"
    assert set(new["hooks"]) == set(claude_setup.EVENTS)


def test_setup_keeps_existing_hooks_and_is_idempotent():
    mine = {"type": "command", "command": "notify-send done"}
    settings = {"model": "opus", "hooks": {"Stop": [{"hooks": [mine]}],
                                           "PreToolUse": [{"matcher": "Bash", "hooks": [mine]}]}}
    once, _ = claude_setup.merge(settings, HOOK, STAT)
    twice, notes = claude_setup.merge(once, HOOK, STAT)
    assert once == twice and "hooks: already installed" in notes
    assert once["model"] == "opus"
    assert once["hooks"]["Stop"][0] == {"hooks": [mine]} and len(once["hooks"]["Stop"]) == 2
    assert once["hooks"]["PreToolUse"] == settings["hooks"]["PreToolUse"]
    assert settings["hooks"]["Stop"] == [{"hooks": [mine]}]        # input not mutated
    back, _ = claude_setup.remove(twice)
    assert back == {**settings, "hooks": settings["hooks"]}


def test_setup_wraps_and_restores_existing_statusline():
    settings = {"statusLine": {"type": "command", "command": "~/bin/line.sh --x 'a b'", "padding": 0}}
    new, notes = claude_setup.merge(settings, HOOK, STAT)
    assert new["statusLine"]["padding"] == 0
    assert new["statusLine"]["command"].startswith(STAT + " --then ")
    assert any("already have one" in n for n in notes)
    again, _ = claude_setup.merge(new, HOOK, STAT)
    assert again["statusLine"] == new["statusLine"]                 # not wrapped twice
    back, _ = claude_setup.remove(new)
    assert back == settings


def test_setup_refuses_odd_shapes():
    with pytest.raises(claude_setup.SetupError):
        claude_setup.merge({"hooks": {"Stop": "oops"}}, HOOK, STAT)
    with pytest.raises(claude_setup.SetupError):
        claude_setup.merge({"hooks": []}, HOOK, STAT)


def test_windows_command_quoting():
    hook, _ = claude_setup.commands(r"C:\Users\Me\bureau\.venv\Scripts\python.exe", windows=True)
    assert hook == "C:/Users/Me/bureau/.venv/Scripts/python.exe -P -m bureau claude-hook"
    hook, _ = claude_setup.commands(r"C:\Users\Me Too\py\python.exe", windows=True)
    assert hook == "'C:/Users/Me Too/py/python.exe' -P -m bureau claude-hook"


def test_setup_main_writes_only_with_write(tmp_path, capsys):
    path, spool = tmp_path / "settings.json", tmp_path / "spool"
    original = '{"theme": "dark"}\n'
    path.write_text(original)
    assert claude_setup.main(path=path, spool=spool) == 0
    assert path.read_text() == original and not spool.exists()
    assert '"statusLine"' in capsys.readouterr().out

    assert claude_setup.main(write=True, path=path, spool=spool, clock=lambda: T0) == 0
    backups = sorted(tmp_path.glob("settings.json.bureau-backup-*"))
    assert len(backups) == 1 and backups[0].read_text() == original
    written = json.loads(path.read_text())
    assert written["theme"] == "dark" and "statusLine" in written
    assert spool.is_dir()
    if os.name == "posix":
        assert spool.stat().st_mode & 0o077 == 0
    assert claude_setup.status(path)["hooks"] == list(claude_setup.EVENTS)

    assert claude_setup.main(write=True, path=path, spool=spool, clock=lambda: T0) == 0   # no change
    assert len(list(tmp_path.glob("settings.json.bureau-backup-*"))) == 1

    assert claude_setup.main(write=True, undo=True, path=path, spool=spool, clock=lambda: T0) == 0
    assert json.loads(path.read_text()) == {"theme": "dark"}
    assert len(list(tmp_path.glob("settings.json.bureau-backup-*"))) == 2   # earlier backup kept
    assert not spool.exists()


def test_setup_main_leaves_invalid_json_alone(tmp_path):
    path = tmp_path / "settings.json"
    path.write_text("{ not json")
    assert claude_setup.main(write=True, path=path, spool=tmp_path / "s") == 1
    assert path.read_text() == "{ not json"
    assert not list(tmp_path.glob("*.bureau-backup-*"))


# ---- tracker --------------------------------------------------------------------
def emit(spool, event, ts, sid=SID, **extra):
    claude_hook.write_event(claude_hook.hook_event(hook_json(event, sid=sid, **extra), ts), spool)


def test_state_machine(spool):
    t = tracker(spool)
    emit(spool, "SessionStart", T0, source="startup")
    t.drain(T0)
    assert t.payload(T0)["sessions"] == []                         # nothing to show before a prompt

    emit(spool, "UserPromptSubmit", T0 + 1)
    t.drain(T0 + 1)
    assert t.payload(T0 + 5)["sessions"] == [
        {"id": "3f2a91c0", "agent": "Claude", "project": "bureau", "state": "working", "age_s": 4}]

    emit(spool, "PermissionRequest", T0 + 10, tool_name="Bash", tool_input={"command": "ls"})
    emit(spool, "Notification", T0 + 16, notification_type="permission_prompt", message="Claude needs…")
    t.drain(T0 + 16)
    [row] = t.payload(T0 + 20)["sessions"]
    assert row["state"] == "permission" and row["detail"] == "Bash" and row["age_s"] == 10

    emit(spool, "PostToolUse", T0 + 30, tool_name="Bash")
    t.drain(T0 + 30)
    [row] = t.payload(T0 + 30)["sessions"]
    assert row["state"] == "working" and "detail" not in row

    emit(spool, "Stop", T0 + 40)
    t.drain(T0 + 40)
    assert t.payload(T0 + 40)["sessions"][0]["state"] == "done"
    emit(spool, "Notification", T0 + 100, notification_type="idle_prompt")
    t.drain(T0 + 100)
    assert t.payload(T0 + 100)["sessions"][0]["state"] == "input"

    emit(spool, "SessionEnd", T0 + 200, reason="exit")
    t.drain(T0 + 200)
    assert t.payload(T0 + 200)["sessions"] == [] and t.sessions == {}


def test_question_state(spool):
    t = tracker(spool)
    emit(spool, "UserPromptSubmit", T0)
    emit(spool, "PermissionRequest", T0 + 5, tool_name="AskUserQuestion", tool_input={"q": "SECRET"})
    emit(spool, "Notification", T0 + 6, notification_type="permission_prompt")   # still a question
    emit(spool, "Notification", T0 + 7, notification_type="idle_prompt")         # not "input"
    t.drain(T0 + 7)
    [row] = t.payload(T0 + 9)["sessions"]
    assert row == {"id": "3f2a91c0", "agent": "Claude", "project": "bureau", "state": "question",
                   "age_s": 4}  # no detail
    emit(spool, "PostToolUse", T0 + 20, tool_name="AskUserQuestion")
    t.drain(T0 + 20)
    assert t.payload(T0 + 20)["sessions"][0]["state"] == "working"
    # An MCP server asking for input is a question too.
    emit(spool, "Notification", T0 + 30, notification_type="elicitation_dialog")
    t.drain(T0 + 30)
    assert t.payload(T0 + 30)["sessions"][0]["state"] == "question"


def test_question_ranks_after_permission_before_input(spool):
    t = tracker(spool)
    states = [("aaaaaaa1", "Notification", {"notification_type": "idle_prompt"}),
              ("aaaaaaa2", "PermissionRequest", {"tool_name": "AskUserQuestion"}),
              ("aaaaaaa3", "PermissionRequest", {"tool_name": "Bash"})]
    for n, (sid, ev, extra) in enumerate(states):
        emit(spool, "UserPromptSubmit", T0 + n, sid=sid)
        emit(spool, ev, T0 + 10 + n, sid=sid, **extra)
    t.drain(T0 + 20)
    data = t.payload(T0 + 20)
    assert [s["state"] for s in data["sessions"]] == ["permission", "question", "input"]
    assert check_claude(data) == []


def test_done_decays_and_idle_sessions_expire(spool):
    t = tracker(spool)
    emit(spool, "UserPromptSubmit", T0, sid="aaaaaaaa")
    emit(spool, "Stop", T0 + 5, sid="aaaaaaaa")
    emit(spool, "UserPromptSubmit", T0 + 5, sid="bbbbbbbb")
    t.drain(T0 + 5)
    t.expire(T0 + 5 + DONE_TTL_S - 1)
    assert len(t.payload(T0)["sessions"]) == 2
    t.expire(T0 + 5 + DONE_TTL_S + 1)
    assert [s["id"] for s in t.payload(T0 + 700)["sessions"]] == ["bbbbbbbb"]
    t.expire(T0 + 5 + 30 * 60 + 1)                                  # 30 min without an event
    assert t.payload(T0 + 2000)["sessions"] == []


def test_events_are_applied_in_timestamp_order(spool):
    t = tracker(spool)
    emit(spool, "Stop", T0 + 9)                                     # written first, happened last
    emit(spool, "UserPromptSubmit", T0 + 1)
    t.drain(T0 + 10)
    assert t.payload(T0 + 10)["sessions"][0]["state"] == "done"


def test_sessions_sorted_by_urgency_max_four(spool):
    t = tracker(spool)
    states = [("aaaaaaa1", "UserPromptSubmit", {}), ("aaaaaaa2", "Stop", {}),
              ("aaaaaaa3", "PermissionRequest", {"tool_name": "Edit"}),
              ("aaaaaaa4", "Notification", {"notification_type": "idle_prompt"}),
              ("aaaaaaa5", "UserPromptSubmit", {}), ("aaaaaaa6", "PermissionRequest", {"tool_name": "Bash"})]
    for n, (sid, ev, extra) in enumerate(states):
        emit(spool, "UserPromptSubmit", T0 + n, sid=sid)
        emit(spool, ev, T0 + 10 + n, sid=sid, **extra)
    t.drain(T0 + 20)
    data = t.payload(T0 + 20)
    assert [(s["id"], s["state"]) for s in data["sessions"]] == [
        ("aaaaaaa3", "permission"), ("aaaaaaa6", "permission"), ("aaaaaaa4", "input"), ("aaaaaaa5", "working")]
    assert check_claude(data) == []


def test_usage_windows(spool):
    t = tracker(spool)
    claude_hook.write_event(claude_hook.status_event(STATUS, T0), spool)
    t.drain(T0)
    # (`lasts`: at the pace of the window so far, neither runs out before it resets)
    assert t.payload(T0 + 35)["usage"] == {"five_hour": {"pct": 42, "resets_in_s": 7165, "lasts": True},
                                           "seven_day": {"pct": 18, "resets_in_s": 400965, "lasts": True},
                                           "age_s": 35}
    assert set(t.payload(T0 + 7200)["usage"]) == {"seven_day", "age_s"}   # 5 h window has reset
    assert "usage" not in t.payload(T0 + 401000)

    old = {**STATUS, "rate_limits": {"five_hour": {"used_percentage": 99, "resets_at": T0 + 9000}}}
    claude_hook.write_event(claude_hook.status_event(old, T0 - 60), spool)  # an older reading
    t.drain(T0 + 1)
    assert t.payload(T0 + 1)["usage"]["five_hour"]["pct"] == 42


def test_spool_hygiene(spool):
    t = tracker(spool)
    (spool / "00000000000000000001-big.json").write_bytes(b'{"v":1,' + b" " * 5000 + b"}")
    (spool / "00000000000000000002-bad.json").write_text("{not json")
    (spool / "00000000000000000003-wrong.json").write_text('{"v":1,"ts":1,"event":"rm -rf"}')
    for name, ts in (("4-old", T0 - 31 * 60), ("5-future", T0 + 3600)):
        (spool / f"0000000000000000000{name}.json").write_text(json.dumps(
            {"v": 1, "ts": ts, "event": "UserPromptSubmit", "session": "cccccccc"}))
    (spool / "00000000000000000006-noid.json").write_text(json.dumps(
        {"v": 1, "ts": T0, "event": "UserPromptSubmit", "session": "../../etc"}))
    stale_tmp = spool / ".x.json.tmp"
    stale_tmp.write_text("{}")
    os.utime(stale_tmp, (T0 - 3600, T0 - 3600))
    if os.name == "posix":
        target = spool.parent / "outside.json"
        target.write_text(json.dumps({"v": 1, "ts": T0, "event": "UserPromptSubmit", "session": "dddddddd"}))
        (spool / "00000000000000000007-link.json").symlink_to(target)
    assert t.drain(T0) == 0
    assert t.sessions == {} and list(spool.iterdir()) == []
    if os.name == "posix":
        assert target.exists()                                    # the link is removed, not its target


def test_drain_is_capped_per_tick(spool):
    t = tracker(spool)
    for n in range(MAX_PER_TICK + 10):
        emit(spool, "UserPromptSubmit", T0, sid=f"{n:08x}")
    assert t.drain(T0) == MAX_PER_TICK
    assert len(spool_files(spool)) == 10
    assert t.drain(T0) == 10


def test_update_sends_on_change_and_every_minute(spool):
    t = tracker(spool)
    first = t.update(T0)
    assert first == {"sessions": []}
    assert t.update(T0 + 1) is None
    emit(spool, "UserPromptSubmit", T0 + 2)
    assert t.update(T0 + 2)["sessions"][0]["state"] == "working"
    assert t.update(T0 + 3) is None                                  # only the age changed
    assert t.update(T0 + 62) is not None                             # a minute since the last one
    t.resend()
    assert t.update(T0 + 63) is not None                             # new connection


def test_tracker_makes_private_spool(tmp_path):
    spool = tmp_path / "s"
    t = ClaudeTracker(ClaudeConfig(True, spool), clock=lambda: T0)
    t.update()
    assert spool.is_dir()
    if os.name == "posix":
        assert spool.stat().st_mode & 0o077 == 0


def test_payload_contract_with_long_names(spool):
    t = tracker(spool)
    emit(spool, "UserPromptSubmit", T0, cwd="/x/" + "日本" * 20)
    emit(spool, "PermissionRequest", T0 + 1, tool_name="T" * 80)
    t.drain(T0 + 1)
    data = t.payload(T0 + 1)
    assert check_claude(data) == []
    json.dumps(data)


def test_config_and_capability(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_TOKEN", "t")
    path = tmp_path / "config.toml"
    path.write_text("[claude]\nenabled = true\n")
    cfg = config.load(path)
    assert cfg.claude.enabled
    assert "claude" in Companion(cfg, providers.load()).capabilities
    assert "claude" not in Companion(Config(), providers.load()).capabilities
    assert "[claude]" in config.EXAMPLE


def test_doctor_reports_claude(tmp_path, monkeypatch, capsys):
    from bureau import __main__ as cli

    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path))
    monkeypatch.setenv("CLAUDE_CONFIG_DIR", str(tmp_path / "claude"))
    monkeypatch.setenv("BUREAU_TOKEN", "t")
    (tmp_path / "config.toml").write_text("[claude]\nenabled = true\n")
    (tmp_path / "claude-spool").mkdir()
    emit(tmp_path / "claude-spool", "UserPromptSubmit", __import__("time").time())
    cli.main(["doctor"])
    out = capsys.readouterr().out
    assert "claude: enabled" in out and "sessions: 1" in out and "hooks installed: none" in out
    assert len(spool_files(tmp_path / "claude-spool")) == 1            # doctor doesn't consume


# ---- end to end ---------------------------------------------------------------
async def test_claude_end_to_end(tmp_path):
    import time

    spool = tmp_path / "spool"
    board = MockBoard("secret", quiet=True)
    server = await websockets.serve(board.handler, "127.0.0.1", 0)
    port = server.sockets[0].getsockname()[1]
    cfg = Config(host="127.0.0.1", port=port, token="secret", claude=ClaudeConfig(True, spool))
    task = asyncio.create_task(Companion(cfg, providers.load()).run(once=True))
    await asyncio.sleep(1.2)                                          # the companion makes the spool
    assert spool.is_dir()
    now = time.time()
    emit(spool, "UserPromptSubmit", now)
    emit(spool, "PermissionRequest", now + 0.01, tool_name="Bash", tool_input={"command": "SECRET"})
    claude_hook.write_event(claude_hook.status_event(
        {**STATUS, "rate_limits": {"five_hour": {"used_percentage": 7, "resets_at": now + 600}}}, now), spool)
    await asyncio.sleep(1.8)
    task.cancel()
    server.close()

    assert "claude" in board.hello.data["capabilities"]
    msgs = [m.data for m in board.received if m.type == "claude"]
    assert msgs[0] == {"sessions": []}
    last = msgs[-1]
    assert last["sessions"][0] | {"age_s": 0} == {"id": "3f2a91c0", "agent": "Claude", "project": "bureau",
                                                  "state": "permission", "detail": "Bash", "age_s": 0}
    assert last["usage"]["five_hour"]["pct"] == 7 and "seven_day" not in last["usage"]
    assert board.problems == []
    assert all("SECRET" not in json.dumps(m) for m in msgs)
    assert spool_files(spool) == []


def test_setup_refreshes_moved_interpreter():
    """A moved venv: re-running setup rewrites our commands instead of keeping a dead path."""
    from bureau import claude_setup as cs
    old_hook, old_status = "/old/venv/bin/python -m bureau claude-hook", "/old/venv/bin/python -m bureau claude-statusline"
    first, _ = cs.merge({}, old_hook, old_status)
    first["statusLine"]["command"] += " --then 'my-line.sh'"
    new_hook, new_status = "/new/venv/bin/python -m bureau claude-hook", "/new/venv/bin/python -m bureau claude-statusline"
    out, notes = cs.merge(first, new_hook, new_status)
    cmds = [h["command"] for ev in cs.EVENTS for g in out["hooks"][ev] for h in g["hooks"]]
    assert cmds and all(c == new_hook for c in cmds)
    assert sum(len(out["hooks"][ev]) for ev in cs.EVENTS) == len(cs.EVENTS)  # not duplicated
    assert out["statusLine"]["command"] == new_status + " --then my-line.sh"
    assert any("updated" in n for n in notes)
    again, notes2 = cs.merge(out, new_hook, new_status)
    assert again == out and any("already installed" in n for n in notes2)


def test_windows_command_is_plain_when_safe():
    """PowerShell can't run a quoted path without `&`; plain forward-slash paths run in every shell."""
    from bureau import claude_setup as cs
    plain = cs.python_command(r"C:\Users\alex\Bureau\.venv\Scripts\python.exe", windows=True)
    assert plain == "C:/Users/alex/Bureau/.venv/Scripts/python.exe"
    assert not cs.windows_needs_git_bash(plain)
    spaced = cs.python_command(r"C:\Program Files\Python313\python.exe", windows=True)
    assert spaced == "'C:/Program Files/Python313/python.exe'" and cs.windows_needs_git_bash(spaced)


def test_git_bash_ignores_wsl(monkeypatch, tmp_path):
    """--then must not pick WSL's System32 bash just because it is first on PATH."""
    import os
    from bureau import claude_hook
    git_root = tmp_path / "Git"
    (git_root / "cmd").mkdir(parents=True)
    (git_root / "cmd" / "git.exe").write_text("")
    (git_root / "bin").mkdir()
    (git_root / "bin" / "bash.exe").write_text("")
    wsl = tmp_path / "System32"
    wsl.mkdir()
    (wsl / "bash.exe").write_text("")
    monkeypatch.setenv("PATH", os.pathsep.join([str(wsl), str(git_root / "cmd")]))
    monkeypatch.setenv("ProgramFiles", str(tmp_path / "nope"))
    assert claude_hook.git_bash() == str(git_root / "bin" / "bash.exe")


def test_git_bash_ignores_the_current_directory(monkeypatch, tmp_path):
    """A repository opened in Claude Code must not choose the shell that runs --then: its own
    git.exe / git.bat and bin/bash.exe are not used, whether found through "." on PATH or the
    current directory (which shutil.which searches first on Windows)."""
    import os
    from bureau import claude_hook
    repo = tmp_path / "repo"
    (repo / "bin").mkdir(parents=True)
    for name in ("git.exe", "git.bat", "git.cmd"):
        (repo / name).write_text("@echo off\n")
    (repo / "bin" / "bash.exe").write_bytes(b"MZ")
    monkeypatch.chdir(repo)
    monkeypatch.delenv("NoDefaultCurrentDirectoryInExePath", raising=False)
    monkeypatch.setenv("PATH", os.pathsep.join([".", "bin", str(tmp_path / "empty")]))
    monkeypatch.setenv("ProgramFiles", str(tmp_path / "nope"))
    assert claude_hook.git_bash() is None


def test_host_port_accepted_after_the_command(monkeypatch, tmp_path, capsys):
    """`bureau pair --host x` used to fail with "unrecognized arguments"."""
    import pytest
    from bureau import __main__ as m, pairing
    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path))
    for argv in (["pair", "--host", "board.local", "--port", "81"],
                 ["--host", "board.local", "--port", "81", "pair"]):
        seen = {}
        monkeypatch.setattr(pairing, "run", lambda host, port, *rest, **kw: seen.update(host=host, port=port) or 0)
        with pytest.raises(SystemExit) as e:
            m.main(argv)
        assert e.value.code == 0, capsys.readouterr().err
        assert seen == {"host": "board.local", "port": 81}
