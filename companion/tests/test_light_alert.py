"""Desk lights turn red when an agent session needs you, then go back to their own colour."""

import json

from bureau.providers.common.claude import ClaudeConfig, ClaudeTracker
from bureau.providers.common.lights import LightConfig, Lights, govee_message

T0 = 1_800_000_000.0


def lights_with(states, more=()):
    """Govee lights that have each reported `states` (None: never answered), plus `more`.
    -> (lights, [(light id, command)] for everything sent to them)."""
    at = {f"10.0.0.{n}": lid for n, lid in enumerate(states, 1)}
    sent = []
    lights = Lights([LightConfig(lid, lid, "govee", ip=ip) for ip, lid in at.items()] + list(more),
                    lambda shortcut: sent.append(("apple", shortcut)),
                    sendto=lambda payload, addr: sent.append((at[addr[0]], json.loads(payload)["msg"])))
    for ip, lid in at.items():
        st = states[lid]
        if st is not None:
            report = {"onOff": int(st["on"]), "brightness": st["brightness"]}
            if "color" in st:
                report["color"] = dict(zip("rgb", st["color"]))
            if "kelvin" in st:
                report["colorTemInKelvin"] = st["kelvin"]
            lights.govee.received(govee_message("devStatus", report), ip)
    return lights, sent


def test_orange_for_five_seconds_then_the_lights_own_colour():
    lights, sent = lights_with({
        "desk": {"on": True, "brightness": 60, "color": (10, 200, 30)},
        "lamp": {"on": False, "brightness": 40, "kelvin": 2700},
    })
    slept = []
    assert lights.alert(["desk", "lamp"], sleep=slept.append) == ["desk", "lamp"]
    assert slept[0] == 5.0
    orange = {"cmd": "colorwc", "data": {"color": {"r": 255, "g": 110, "b": 0}, "colorTemInKelvin": 0}}
    first = sent[:3]          # before the 5 s
    assert ("desk", orange) in first and ("lamp", {"cmd": "turn", "data": {"value": 1}}) in first
    assert ("lamp", orange) in first
    back = sent[3:]
    assert ("desk", {"cmd": "colorwc", "data": {"color": {"r": 10, "g": 200, "b": 30}, "colorTemInKelvin": 0}}) in back
    assert ("lamp", {"cmd": "colorwc", "data": {"color": {"r": 0, "g": 0, "b": 0}, "colorTemInKelvin": 2700}}) in back
    assert ("lamp", {"cmd": "turn", "data": {"value": 0}}) in back      # it was off: off again
    assert ("desk", {"cmd": "turn", "data": {"value": 0}}) not in sent  # it was on: never switched off


def test_lights_that_couldnt_be_put_back_are_left_alone():
    lights, sent = lights_with({
        "silent": None,                                          # never answered
        "nocolour": {"on": True, "brightness": 50},              # its colour isn't known
    }, more=[LightConfig("hue", "Hue", "apple", on="On", off="Off"),
             LightConfig("movie", "Movie", "apple", shortcut="Movie")])
    assert lights.alert(["silent", "nocolour", "hue", "movie", "nope"], sleep=lambda s: None) == []
    assert sent == []


def test_the_tracker_reports_a_new_wait_once():
    t = ClaudeTracker(ClaudeConfig(True, None, flash_lights=("desk",), done_delay_s=0), clock=lambda: T0)
    sid = "1e98f4c7"

    def ev(name, ts, **extra):
        t.apply({"ts": ts, "event": name, "session": sid, **extra})

    ev("UserPromptSubmit", T0)
    assert t.take_alerts() == []                                   # working: nothing to do
    ev("PermissionRequest", T0 + 1, tool="Bash")
    assert t.take_alerts() == [(sid, "permission")]
    ev("Notification", T0 + 2, notification_type="permission_prompt")
    assert t.take_alerts() == []                                   # still the same wait
    ev("PostToolUse", T0 + 3, tool="Bash")
    ev("Stop", T0 + 4)
    ev("Notification", T0 + 64, notification_type="idle_prompt")
    assert t.take_alerts() == [(sid, "input")]                     # its turn ended
    ev("Notification", T0 + 364, notification_type="idle_prompt")  # omp's heartbeat
    assert t.take_alerts() == []


def test_flash_on_narrows_what_counts():
    t = ClaudeTracker(ClaudeConfig(True, None, flash_on=("permission", "question")), clock=lambda: T0)
    t.apply({"ts": T0, "event": "Notification", "session": "1e98f4c7", "notification_type": "idle_prompt"})
    assert t.take_alerts() == []


def test_the_current_session_reaching_90_percent_turns_red_once_per_window(tmp_path):
    cfg = ClaudeConfig(True, tmp_path / "spool", state=tmp_path / "claude-state.json",
                       flash_lights=("desk",), usage_alert_pct=90)
    t = ClaudeTracker(cfg, clock=lambda: T0)

    def reading(ts, pct, resets_at=T0 + 3600):
        t.apply({"ts": ts, "event": "StatusLine", "rate_limits": {"five_hour": {"pct": pct, "resets_at": resets_at}}})

    reading(T0, 85.0)
    assert t.take_usage_alert() is False
    reading(T0 + 60, 90.0)
    assert t.take_usage_alert() is True                 # it got there
    reading(T0 + 120, 88.0)                              # readings that bounce (two sources)...
    reading(T0 + 180, 93.0)
    assert t.take_usage_alert() is False                 # ...don't repeat it in the same window
    t.update(T0 + 181)                                   # saved

    again = ClaudeTracker(cfg, clock=lambda: T0)         # a companion restart
    again.start()
    again.apply({"ts": T0 + 240, "event": "StatusLine",
                 "rate_limits": {"five_hour": {"pct": 95.0, "resets_at": T0 + 3600}}})
    assert again.take_usage_alert() is False             # still the same window
    again.apply({"ts": T0 + 4000, "event": "StatusLine",  # the next window, used up fast
                 "rate_limits": {"five_hour": {"pct": 91.0, "resets_at": T0 + 3600 + 18000}}})
    assert again.take_usage_alert() is True


def test_no_usage_alert_unless_asked_for():
    t = ClaudeTracker(ClaudeConfig(True, None), clock=lambda: T0)
    t.apply({"ts": T0, "event": "StatusLine", "rate_limits": {"five_hour": {"pct": 99.0, "resets_at": T0 + 60}}})
    assert t.take_usage_alert() is False


def test_a_wait_replayed_after_a_restart_doesnt_alert():
    # The companion was down; the spool still holds a question from 20 minutes ago.
    t = ClaudeTracker(ClaudeConfig(True, None, flash_lights=("desk",)), clock=lambda: T0 + 1200)
    t.apply({"ts": T0, "event": "PermissionRequest", "session": "1e98f4c7", "tool": "AskUserQuestion"})
    assert t.take_alerts() == []
    t.apply({"ts": T0 + 1190, "event": "PermissionRequest", "session": "2e98f4c7", "tool": "Bash"})
    assert t.take_alerts() == [("2e98f4c7", "permission")]


def test_flash_settings_forgive_easy_slips(tmp_path, monkeypatch):
    from bureau import config
    monkeypatch.setattr(config, "get_token", lambda: "")
    cfg = tmp_path / "config.toml"
    cfg.write_text('[claude]\nenabled = true\nflash_lights = "desk"\nflash_on = ["question", 7]\n', encoding="utf-8")
    c = config.load(cfg).claude
    assert c.flash_lights == ("desk",) and c.flash_on == ("question",) and c.usage_alert_pct == 90
    cfg.write_text("claude = true\n", encoding="utf-8")       # not a table: just off, not an error
    assert config.load(cfg).claude.flash_lights == ()
