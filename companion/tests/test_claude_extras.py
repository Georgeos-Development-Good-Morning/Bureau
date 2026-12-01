"""Agents extras: token totals, the pace forecast, quieter "done" alerts, "Show on PC"."""

import datetime as dt
import json
import os
import sys

import pytest

from bureau import claude_hook, providers
from bureau.app import Companion
from bureau.config import Config
from bureau.protocol import Message
from bureau.providers.base import ActionError
from bureau.providers.common.claude import (PACE, ClaudeConfig, ClaudeTracker, forecast,
                                            parse_event)
from bureau.providers.common.claude_tokens import TokenStats, friendly_model
from bureau.tools.mock_board import check_claude, check_tokens
from bureau import window_focus

T0 = 1_800_000_000.0
SID = "1e98f4c7"


# ---- token totals ---------------------------------------------------------------------
# Days are the computer's local days, so the test's times are built in local time (any zone).
NOW = dt.datetime(2026, 1, 15, 12, 0).timestamp()


def at(day, hour, minute=0):
    """A transcript timestamp: January `day` 2026, local time, as the UTC string Claude Code writes."""
    local = dt.datetime(2026, 1, day, hour, minute).astimezone()
    return local.astimezone(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def line(model="claude-opus-4-5-20251101", ts="2027-01-15T12:00:00Z", inp=10, out=20, cache=5, read=99999,
         mid="msg_1", rid="req_1", kind="assistant", **extra):
    msg = {"id": mid, "model": model, "role": "assistant", "content": [{"type": "text", "text": "SECRET-REPLY"}],
           "usage": {"input_tokens": inp, "output_tokens": out, "cache_creation_input_tokens": cache,
                     "cache_read_input_tokens": read}}
    return (json.dumps({"type": kind, "timestamp": ts, "requestId": rid, "message": msg, **extra}) + "\n").encode()


@pytest.fixture
def projects(tmp_path):
    d = tmp_path / "projects" / "proj-a"
    d.mkdir(parents=True)
    return d


def stats_at(projects, now):
    return TokenStats(projects.parent, clock=lambda: now)



def test_friendly_model_names():
    assert friendly_model("claude-opus-4-5-20251101") == "Opus 4.5"
    assert friendly_model("claude-sonnet-4-20250514") == "Sonnet 4"
    assert friendly_model("claude-3-5-haiku-20241022") == "Haiku 3.5"
    assert friendly_model("claude-haiku-4-5") == "Haiku 4.5"
    assert friendly_model("claude-opus-4-5[1m]") == "Opus 4.5"
    assert friendly_model("something-else-entirely-long-name") == "something-else-"    # cut to 15 bytes
    assert len(friendly_model("é" * 40).encode()) <= 15


def test_tokens_are_summed_per_day_and_model_without_cache_reads(projects):
    (projects / "s1.jsonl").write_bytes(
        line(ts=at(15, 10, 0), mid="a") + line(ts=at(14, 10, 0), mid="b", inp=100, out=0, cache=0)
        + line(model="claude-sonnet-4-5", ts=at(15, 11, 0), mid="c", inp=1, out=1, cache=1))
    s = stats_at(projects, NOW)
    s.scan()
    snap = s.snapshot()
    assert snap["days"][-1] == 35 + 3 and snap["days"][-2] == 100 and sum(snap["days"]) == 138
    assert snap["models"] == [{"name": "Opus 4.5", "tokens": 135}, {"name": "Sonnet 4.5", "tokens": 3}]
    assert check_tokens(snap) == []


def test_only_counts_are_kept(projects):
    (projects / "s1.jsonl").write_bytes(line(ts=at(15, 10, 0)))
    s = stats_at(projects, NOW)
    s.scan()
    state = json.dumps([s._days, s._offsets, s.snapshot()], default=str)
    assert "SECRET" not in state


def test_a_streamed_message_counts_once_and_junk_is_skipped(projects):
    (projects / "s1.jsonl").write_bytes(
        line(ts=at(15, 10, 0)) * 3                       # the same response, written 3 times
        + b"not json at all\n" + b'{"usage": 1}\n' + b"[]\n" + b'{"type":"assistant","message":{"usage":5}}\n'
        + line(kind="user", ts=at(15, 10, 0), mid="u", rid="u")
        + line(model="<synthetic>", ts=at(15, 10, 0), mid="x", rid="x")
        + line(ts="yesterday-ish", mid="y", rid="y")
        + line(inp=True, out=-5, cache="9", ts=at(15, 10, 0), mid="z", rid="z"))
    s = stats_at(projects, NOW)
    s.scan()
    assert s.snapshot()["days"][-1] == 35         # only the first copy of the real one


def test_scan_is_incremental_and_waits_for_a_whole_line(projects):
    f = projects / "s1.jsonl"
    f.write_bytes(line(ts=at(15, 10, 0), mid="a"))
    s = stats_at(projects, NOW)
    s.scan()
    assert s.snapshot()["days"][-1] == 35
    second = line(ts=at(15, 10, 30), mid="b")
    with open(f, "ab") as fh:
        fh.write(second[:40])                      # a line still being written
    s.scan()
    assert s.snapshot()["days"][-1] == 35
    with open(f, "ab") as fh:
        fh.write(second[40:])
    s.scan()
    assert s.snapshot()["days"][-1] == 70
    s.scan()                                       # nothing new: nothing counted again
    assert s.snapshot()["days"][-1] == 70


def test_nothing_to_show_is_none_never_zeros(projects, tmp_path):
    assert TokenStats(tmp_path / "missing", clock=lambda: NOW).snapshot() is None
    s = stats_at(projects, NOW)
    s.scan()
    assert s.snapshot() is None                    # a projects folder with nothing in it
    (projects / "old.jsonl").write_bytes(line(ts="2025-06-01T10:00:00Z"))
    s.scan()
    assert s.snapshot() is None                    # nothing in the last week


def test_old_days_fall_out_of_the_week(projects):
    (projects / "s1.jsonl").write_bytes(line(ts=at(9, 10), mid="a") + line(ts=at(8, 10), mid="b"))
    s = stats_at(projects, NOW)                    # the 15th: the week is the 9th to the 15th
    s.scan()
    assert s.snapshot()["days"] == [35, 0, 0, 0, 0, 0, 0]
    later = TokenStats(projects.parent, clock=lambda: NOW + 86400)      # a day on: the 9th has left the week
    later.scan()
    assert later.snapshot() is None


def test_the_tracker_sends_tokens_only_when_known(projects, tmp_path):
    cfg = ClaudeConfig(True, tmp_path / "spool")
    t = ClaudeTracker(cfg, clock=lambda: NOW, tokens=stats_at(projects, NOW))
    assert "tokens" not in t.payload(NOW)
    (projects / "s1.jsonl").write_bytes(line(ts=at(15, 10, 0)))
    t.tokens.scan()
    data = t.payload(NOW)
    assert data["tokens"]["days"][-1] == 35 and check_claude(data) == []
    assert "tokens" not in ClaudeTracker(cfg, clock=lambda: NOW).payload(NOW)


# ---- pace forecast --------------------------------------------------------------------
H = 3600


def test_forecast_from_recent_readings():
    resets = T0 + 4 * H
    samples = [(T0 - 30 * 60, 30.0, resets), (T0, 40.0, resets)]      # 10 % in half an hour
    kind, eta = forecast(samples, 40.0, resets, T0, "five_hour")
    assert kind == "eta" and eta == 3 * H                             # 60 % more at 20 %/h
    kind, _ = forecast([(T0 - 30 * 60, 30.0, resets), (T0, 31.0, resets)], 31.0, resets, T0, "five_hour")
    assert kind == "lasts"                                            # it would take longer than the window has


def test_forecast_falls_back_to_the_pace_since_the_window_began():
    resets = T0 + 2 * H                                               # 3 h in
    assert forecast([], 90.0, resets, T0, "five_hour") == ("eta", 1200)      # 30 %/h: 10 % more in 20 minutes
    assert forecast([], 60.0, resets, T0, "five_hour") == ("lasts", 0)       # 20 %/h: 100 % exactly at the reset
    assert forecast([], 20.0, resets, T0, "five_hour") == ("lasts", 0)


def test_forecast_unknown_when_too_early_or_empty():
    resets = T0 + 4.9 * H                                             # 6 minutes in: too early
    assert forecast([], 10.0, resets, T0, "five_hour") is None
    assert forecast([], 0.0, T0 + 2 * H, T0, "five_hour") is None     # nothing used yet: no pace to read
    assert forecast([(T0 - 60, 10.0, resets), (T0, 11.0, resets)], 11.0, resets, T0, "five_hour") is None


def test_forecast_full_and_flat():
    resets = T0 + 2 * H
    assert forecast([], 100.0, resets, T0, "five_hour") == ("eta", 0)
    flat = [(T0 - 40 * 60, 50.0, resets), (T0, 50.0, resets)]
    assert forecast(flat, 50.0, resets, T0, "five_hour") == ("lasts", 0)
    other_window = [(T0 - 40 * 60, 10.0, resets + 5 * H), (T0, 90.0, resets + 5 * H)]   # the window before: ignored
    assert forecast(other_window, 50.0, resets, T0, "five_hour") == ("lasts", 0)    # falls back to the average
    assert set(PACE) == {"five_hour", "seven_day"}


def status(ts, pct, resets, window="five_hour"):
    return {"ts": ts, "event": "StatusLine", "rate_limits": {window: {"pct": pct, "resets_at": resets}}}


def test_the_payload_carries_the_forecast():
    t = ClaudeTracker(ClaudeConfig(True, None), clock=lambda: T0)
    resets = T0 + 3 * H
    t.apply(status(T0 - 1800, 20.0, resets))
    t.apply(status(T0, 40.0, resets))                                 # 40 % an hour: out in 1.5 h
    w = t.payload(T0)["usage"]["five_hour"]
    assert w["pct"] == 40 and w["eta_s"] == 5400 and "lasts" not in w
    t.apply(status(T0 + 1800, 41.0, resets))
    w = t.payload(T0 + 1800)["usage"]["five_hour"]
    assert w.get("lasts") is True and "eta_s" not in w
    assert check_claude(t.payload(T0 + 1800)) == []
    assert "eta_s" not in t.payload(T0 + 1800 + 20 * 60)["usage"]["five_hour"]     # reading is stale now


# ---- quieter "done" alerts ------------------------------------------------------------
class FakeFocus:
    def __init__(self, front=None, ok=True, can=True):
        self.front, self.ok, self.can, self.shown = front, ok, can, []

    def available(self):
        return self.can

    def foreground_pid(self):
        return self.front

    def show(self, pids):
        self.shown.append(list(pids))
        if isinstance(self.ok, BaseException):
            raise self.ok


def tr(focus=None, delay=30.0, **kw):
    t = ClaudeTracker(ClaudeConfig(True, None, flash_lights=("desk",), done_delay_s=delay, **kw),
                      clock=lambda: T0, focus=focus or FakeFocus())
    return t


def ev(t, name, ts, sid=SID, **extra):
    t.apply({"ts": ts, "event": name, "session": sid, **extra})


def test_a_finished_turn_alerts_only_after_the_delay():
    t = tr(delay=30)
    ev(t, "UserPromptSubmit", T0)
    ev(t, "Notification", T0 + 5, notification_type="idle_prompt")    # its turn ended
    assert t.take_alerts(T0 + 5) == []
    assert t.take_alerts(T0 + 34) == []
    assert t.take_alerts(T0 + 36) == [(SID, "input")]
    assert t.take_alerts(T0 + 40) == []                                # once


def test_a_session_that_goes_on_before_the_delay_never_alerts():
    t = tr(delay=30)
    ev(t, "Notification", T0, notification_type="idle_prompt")
    ev(t, "UserPromptSubmit", T0 + 10)                                 # you answered
    assert t.take_alerts(T0 + 60) == []


def test_permission_and_question_stay_immediate_whatever_the_delay():
    t = tr(delay=300)
    ev(t, "PermissionRequest", T0, tool="Bash")
    ev(t, "PermissionRequest", T0, sid="aaaaaaa2", tool="AskUserQuestion")
    assert sorted(t.take_alerts(T0)) == [(SID, "permission"), ("aaaaaaa2", "question")]


def test_a_replayed_finished_turn_is_still_too_old():
    t = tr(delay=30)
    ev(t, "Notification", T0 - 600, notification_type="idle_prompt")
    assert t.take_alerts(T0) == []


def test_the_terminal_in_front_clears_the_alert_and_the_waiting():
    focus = FakeFocus()
    t = tr(focus, delay=30)
    ev(t, "UserPromptSubmit", T0, pids=[500, 600])
    ev(t, "Notification", T0 + 1, notification_type="idle_prompt", pids=[500, 600])
    assert t.payload(T0 + 2)["sessions"][0]["state"] == "input"
    focus.front = 600                                                  # you looked at the terminal
    t.update(T0 + 10)
    assert t.payload(T0 + 11)["sessions"][0]["state"] == "done"        # no longer calling for you
    focus.front = 999
    assert t.take_alerts(T0 + 60) == []
    ev(t, "UserPromptSubmit", T0 + 70)                                 # a new turn...
    ev(t, "Notification", T0 + 80, notification_type="idle_prompt")
    assert t.payload(T0 + 81)["sessions"][0]["state"] == "input"       # ...is news again
    assert t.take_alerts(T0 + 111) == [(SID, "input")]


def test_a_blocked_session_is_not_demoted_by_looking_at_it():
    focus = FakeFocus(front=600)
    t = tr(focus)
    ev(t, "PermissionRequest", T0, tool="Bash", pids=[600])
    t.update(T0 + 1)
    assert t.payload(T0 + 2)["sessions"][0]["state"] == "permission"
    assert t.take_alerts(T0 + 2) == []                                 # but no flash: it is open in front of you


def test_without_window_support_nothing_is_cleared():
    t = tr(FakeFocus(front=600, can=False), delay=0)
    ev(t, "Notification", T0, notification_type="idle_prompt", pids=[600])
    t.update(T0 + 1)
    assert t.payload(T0 + 1)["sessions"][0]["state"] == "input"
    assert "can_show" not in t.payload(T0 + 1)["sessions"][0]


def test_the_ordering_rule_holds_when_a_session_is_shown_as_done():
    focus = FakeFocus(front=600)
    t = tr(focus)
    ev(t, "Notification", T0, notification_type="idle_prompt", pids=[600])
    ev(t, "UserPromptSubmit", T0 + 1, sid="bbbbbbb2")
    t.update(T0 + 2)
    data = t.payload(T0 + 3)
    assert [s["state"] for s in data["sessions"]] == ["working", "done"] and check_claude(data) == []


# ---- show on PC -----------------------------------------------------------------------
def test_show_looks_the_session_up_and_hands_its_windows_to_the_focus():
    focus = FakeFocus()
    t = tr(focus)
    ev(t, "PermissionRequest", T0, tool="Bash", pids=[10, 20, 30])
    t.show(SID)
    assert focus.shown == [[10, 20, 30]]
    with pytest.raises(ActionError, match="unknown id"):
        t.show("deadbeef")
    ev(t, "PermissionRequest", T0, sid="aaaaaaa2", tool="Bash")      # no pids recorded
    with pytest.raises(ActionError, match="not supported"):
        t.show("aaaaaaa2")
    with pytest.raises(ActionError, match="unknown id"):
        t.show(object())


def test_only_sessions_that_can_be_shown_say_so():
    t = tr()
    ev(t, "PermissionRequest", T0, tool="Bash", pids=[10])
    ev(t, "UserPromptSubmit", T0 + 1, sid="aaaaaaa2")
    rows = {s["id"]: s for s in t.payload(T0 + 2)["sessions"]}
    assert rows[SID]["can_show"] is True and "can_show" not in rows["aaaaaaa2"]
    assert check_claude(t.payload(T0 + 2)) == []


def test_pids_in_spool_files_are_checked():
    base = {"v": 1, "ts": T0, "event": "Stop", "session": SID}
    assert parse_event(json.dumps({**base, "pids": [1, 22, 333]}).encode())["pids"] == [1, 22, 333]
    assert parse_event(json.dumps({**base, "pids": [True, -1, 0, 2**31, "7", 1.5, 8]}).encode())["pids"] == [8]
    assert "pids" not in parse_event(json.dumps({**base, "pids": "1,2"}).encode())
    assert "pids" not in parse_event(json.dumps({**base, "pids": []}).encode())
    assert len(parse_event(json.dumps({**base, "pids": list(range(1, 40))}).encode())["pids"]) == claude_hook.PIDS_MAX


def test_pids_survive_a_restart(tmp_path):
    cfg = ClaudeConfig(True, tmp_path / "spool", state=tmp_path / "state.json")
    t = ClaudeTracker(cfg, clock=lambda: T0, focus=FakeFocus())
    ev(t, "PermissionRequest", T0, tool="Bash", pids=[10, 20])
    t.update(T0 + 1)
    again = ClaudeTracker(cfg, clock=lambda: T0, focus=FakeFocus())
    again.start()
    assert again.sessions[SID].pids == [10, 20]
    bad = json.loads(cfg.state.read_text())
    bad["sessions"][0]["pids"] = ["x"]
    cfg.state.write_text(json.dumps(bad))
    worse = ClaudeTracker(cfg, clock=lambda: T0, focus=FakeFocus())
    worse.start()
    assert SID not in worse.sessions


def test_the_hook_records_its_process_chain_for_the_events_that_name_a_terminal():
    obj = {"session_id": SID + "-aaaa", "cwd": "/x/bureau", "hook_event_name": "UserPromptSubmit"}
    assert claude_hook.hook_event(obj, T0, lambda: [5, 6])["pids"] == [5, 6]
    assert "pids" not in claude_hook.hook_event(obj, T0)
    assert "pids" not in claude_hook.hook_event({**obj, "hook_event_name": "PostToolUse"}, T0, lambda: [5])
    assert "pids" not in claude_hook.hook_event(obj, T0, lambda: [])
    chain = claude_hook.process_chain()
    assert isinstance(chain, list) and all(isinstance(p, int) and p > 0 for p in chain)
    assert os.getpid() not in chain


# ---- window_focus ---------------------------------------------------------------------
def test_the_terminal_window_is_the_outermost_process_with_one():
    windows = [(1001, 40), (1002, 30), (1003, 20)]                    # topmost first
    assert window_focus.find_window([10, 20, 30], windows) == 1002    # 30 is nearest the end of the chain
    assert window_focus.find_window([10, 20], windows) == 1003
    assert window_focus.find_window([99], windows) is None
    assert window_focus.find_window([], windows) is None


@pytest.mark.skipif(sys.platform == "win32", reason="the not-Windows behaviour")
def test_off_windows_nothing_can_be_shown():
    assert not window_focus.available() and window_focus.foreground_pid() is None
    with pytest.raises(NotImplementedError):
        window_focus.show([1])


@pytest.mark.skipif(sys.platform != "win32", reason="needs a desktop")
def test_the_foreground_window_has_an_owner_on_windows():
    assert window_focus.available()
    pid = window_focus.foreground_pid()
    assert pid is None or pid > 0       # None when the session is locked or headless


# ---- the action -----------------------------------------------------------------------
def companion(focus):
    p = providers.load()
    c = Companion(Config(claude=ClaudeConfig(True, None, token_stats=False)), p)
    c.claude.focus = focus
    return c


async def act(c, aid):
    return await c.handle(Message("action", {"kind": "agent", "id": aid}))


async def test_the_board_can_only_name_a_known_session():
    focus = FakeFocus()
    c = companion(focus)
    ev(c.claude, "PermissionRequest", T0, tool="Bash", pids=[10, 20])
    reply = await act(c, f"show:{SID}")
    assert reply.type == "action_result" and reply.data == {"id": f"show:{SID}", "kind": "agent", "ok": True}
    assert focus.shown == [[10, 20]]
    c._show_at = float("-inf")
    for bad, why in (("show:deadbeef", "unknown id"), ("show:", "unknown id"), ("hide:" + SID, "unknown id"),
                     (SID, "unknown id"), ("show:" + SID + "; calc", "unknown id"), ("show:../../x", "unknown id")):
        c._show_at = float("-inf")
        reply = await act(c, bad)
        assert reply.data["ok"] is False and reply.data["error"] == why, bad
    assert focus.shown == [[10, 20]]                                    # nothing else was reached for


async def test_show_results_name_what_went_wrong():
    for err, why in ((FileNotFoundError(), "not found"), (PermissionError(), "permission denied"),
                     (NotImplementedError(), "not supported")):
        focus = FakeFocus(ok=err)
        c = companion(focus)
        ev(c.claude, "PermissionRequest", T0, tool="Bash", pids=[10])
        reply = await act(c, f"show:{SID}")
        assert reply.data["ok"] is False and reply.data["error"] == why


async def test_show_is_rate_limited_and_agent_is_a_known_kind():
    c = companion(FakeFocus())
    ev(c.claude, "PermissionRequest", T0, tool="Bash", pids=[10])
    assert (await act(c, f"show:{SID}")).data["ok"] is True
    again = await act(c, f"show:{SID}")
    assert again.data["ok"] is False and again.data["error"] == "too soon"


# ---- config ---------------------------------------------------------------------------
def test_done_delay_and_token_stats_settings(tmp_path, monkeypatch):
    from bureau import config
    monkeypatch.setattr(config, "get_token", lambda: "")
    cfg = tmp_path / "config.toml"

    def load(text):
        cfg.write_text(text, encoding="utf-8")
        return config.load(cfg).claude

    c = load("[claude]\nenabled = true\n")
    assert c.done_delay_s == 30.0 and c.token_stats is True
    c = load("[claude]\nenabled = true\ndone_delay_s = 5\ntoken_stats = false\n")
    assert c.done_delay_s == 5.0 and c.token_stats is False
    assert load("[claude]\nenabled = true\ndone_delay_s = 0\n").done_delay_s == 0.0
    assert load("[claude]\nenabled = true\ndone_delay_s = -4\n").done_delay_s == 0.0
    assert load("[claude]\nenabled = true\ndone_delay_s = 99999\n").done_delay_s == 3600.0
    assert load('[claude]\nenabled = true\ndone_delay_s = "soon"\n').done_delay_s == 30.0
    assert load("[claude]\nenabled = true\ndone_delay_s = true\n").done_delay_s == 30.0
    assert load("[claude]\nenabled = false\n").token_stats is False
