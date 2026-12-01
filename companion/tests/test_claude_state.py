"""The Agents page's sessions survive a companion restart, and idle sessions stay up."""

import json

from bureau import claude_hook
from bureau.providers.common.claude import IDLE_MAX_AGE_S, MAX_AGE_S, ClaudeConfig, ClaudeTracker

T0 = 1_800_000_000.0
SID = "1e98f4c7-04ab-46d7-9921-fd2acdcecfd5"


def emit(spool, event, ts, **extra):
    ev = {"hook_event_name": event, "session_id": SID, "cwd": r"E:\Wampoon\htdocs\fire-api", **extra}
    claude_hook.write_event(claude_hook.hook_event(ev, ts), spool)


def test_a_restarted_companion_still_shows_a_waiting_session(tmp_path):
    cfg = ClaudeConfig(True, tmp_path / "spool", state=tmp_path / "claude-state.json")
    t = ClaudeTracker(cfg, clock=lambda: T0)
    t.start()
    emit(cfg.spool, "UserPromptSubmit", T0)
    emit(cfg.spool, "Stop", T0 + 20)
    emit(cfg.spool, "Notification", T0 + 80, notification_type="idle_prompt")
    assert t.update(T0 + 81)["sessions"][0]["state"] == "input"

    # The companion restarts. Claude Code sends nothing while it waits for you...
    again = ClaudeTracker(cfg, clock=lambda: T0)
    data = again.update(T0 + 600)
    # ...and the session is still there, as it was.
    assert [(s["project"], s["state"]) for s in data["sessions"]] == [("fire-api", "input")]


def test_a_session_waiting_for_you_outlives_the_silent_session_cut_off(tmp_path):
    t = ClaudeTracker(ClaudeConfig(True, tmp_path / "spool"), clock=lambda: T0)
    t.start()
    emit(t.spool, "UserPromptSubmit", T0)
    emit(t.spool, "Notification", T0 + 60, notification_type="idle_prompt")
    t.drain(T0 + 60)
    t.expire(T0 + 60 + MAX_AGE_S + 1)
    assert t.payload(T0 + 60 + MAX_AGE_S + 1)["sessions"][0]["state"] == "input"
    t.expire(T0 + 60 + IDLE_MAX_AGE_S + 1)
    assert t.sessions == {}
    # A working session that falls silent that long has ended without saying so.
    emit(t.spool, "UserPromptSubmit", T0 + 100)
    t.drain(T0 + 100)
    t.expire(T0 + 100 + MAX_AGE_S + 1)
    assert t.sessions == {}


def test_a_damaged_state_file_is_ignored(tmp_path):
    cfg = ClaudeConfig(True, tmp_path / "spool", state=tmp_path / "claude-state.json")
    cfg.state.write_text('{"sessions": [{"id": "../../x", "state": "input"}, 5], "usage": "x"}', encoding="utf-8")
    t = ClaudeTracker(cfg, clock=lambda: T0)
    assert t.update(T0)["sessions"] == [] and "usage" not in t.payload(T0)


def test_bad_entries_in_the_state_file_are_dropped_not_crashed_on(tmp_path):
    cfg = ClaudeConfig(True, tmp_path / "spool", state=tmp_path / "claude-state.json")
    good = {"id": "1e98f4c7", "project": "fire-api", "state": "input", "detail": None, "since": T0, "last": T0}
    cfg.state.write_text(json.dumps({
        "sessions": [good, dict(good, id="2e98f4c7", project=7)],             # a number for a name
        "usage": {"five_hour": {"pct": "42", "resets_at": T0 + 9},             # a string pct
                  "seven_day": {"pct": 9.0, "resets_at": T0 + 900}},
        "usage_ts": T0,
        "model_usage": {"pct": 1.0, "resets_at": T0 + 900}, "model_ts": T0,    # no label
    }), encoding="utf-8")
    t = ClaudeTracker(cfg, clock=lambda: T0)
    data = t.update(T0 + 1)          # every tick keeps working
    assert [s["project"] for s in data["sessions"]] == ["fire-api"]
    assert data["usage"] == {"seven_day": {"pct": 9, "resets_in_s": 899, "lasts": True}, "age_s": 1}
