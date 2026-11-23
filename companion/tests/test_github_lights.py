"""GitHub parsing and light control, with samples and a fake light (no real network)."""

import json
import socket
import threading
import time

from bureau import config
from bureau.providers.common.github import Github, GithubConfig, parse_ci, parse_contributions
from bureau.providers.common.lights import (LightConfig, Lights, govee_message,
                                            parse_govee_status)

LEVELS = ["NONE", "FIRST_QUARTILE", "SECOND_QUARTILE", "THIRD_QUARTILE", "FOURTH_QUARTILE"]


def calendar(counts):
    """A GraphQL reply for a list of daily counts, oldest first, split into weeks of 7."""
    days = [{"contributionCount": c, "contributionLevel": LEVELS[min(c, 4)]} for c in counts]
    weeks = [{"contributionDays": days[i:i + 7]} for i in range(0, len(days), 7)]
    return {"data": {"viewer": {"login": "octo", "contributionsCollection": {
        "contributionCalendar": {"totalContributions": sum(counts), "weeks": weeks}}}}}


def test_contributions_weeks_total_and_streak():
    out = parse_contributions(calendar([0] * 7 + [1, 2, 3, 4, 9, 0, 1] + [2, 1, 1]))
    assert out["user"] == "octo" and out["total"] == 24
    assert out["weeks"] == ["0000000", "1234401", "211"]     # last week is the short, current one
    assert out["streak"] == 4                                 # 1, then 2 1 1


def test_streak_is_not_zero_before_todays_first_commit():
    assert parse_contributions(calendar([1, 1, 1, 0]))["streak"] == 3
    assert parse_contributions(calendar([1, 1, 0, 0]))["streak"] == 0


def test_contributions_keeps_only_the_last_20_weeks_and_survives_junk():
    assert len(parse_contributions(calendar([1] * 7 * 53))["weeks"]) == 20
    for junk in (None, {}, {"data": None}, {"data": {"viewer": None}}):
        assert parse_contributions(junk) == {"user": "", "total": 0, "streak": 0, "weeks": []}


def test_ci_status():
    run = lambda status, conclusion=None: {"workflow_runs": [{"status": status, "conclusion": conclusion}]}
    assert parse_ci(run("completed", "success")) == "success"
    assert parse_ci(run("completed", "failure")) == "failure"
    assert parse_ci(run("completed", "timed_out")) == "failure"
    assert parse_ci(run("completed", "cancelled")) == "unknown"
    assert parse_ci(run("in_progress")) == "running"
    assert parse_ci(run("queued")) == "running"
    assert parse_ci({"workflow_runs": []}) == "unknown"
    assert parse_ci(None) == "unknown"


def test_github_read(monkeypatch):
    def fake_call(self, path, body=None):
        if path == "/graphql":
            return calendar([1, 2])
        if path.startswith("/search/issues"):
            return {"total_count": 3 if "author" in path else 1}
        if path.startswith("/repos/me/broken"):
            raise OSError("404")
        return {"workflow_runs": [{"status": "completed", "conclusion": "success"}]}

    monkeypatch.setattr(Github, "_call", fake_call)
    out = Github(GithubConfig(token="t", repos=["me/app", "me/broken"])).read()
    assert out["user"] == "octo" and out["weeks"] == ["12"]
    assert out["counts"] == {"prs": 3, "reviews": 1, "issues": 1}
    assert out["ci"] == [{"repo": "app", "status": "success"}, {"repo": "broken", "status": "unknown"}]
    assert Github(GithubConfig()).capabilities == set()


def test_govee_messages():
    assert json.loads(govee_message("turn", {"value": 1})) == {"msg": {"cmd": "turn", "data": {"value": 1}}}
    status = govee_message("devStatus", {"onOff": 1, "brightness": 80, "color": {"r": 1, "g": 2, "b": 3}})
    assert parse_govee_status(status) == {"on": True, "brightness": 80}
    assert parse_govee_status(govee_message("scan", {})) is None
    assert parse_govee_status(b"not json") is None
    assert parse_govee_status(b'{"msg": {"cmd": "devStatus", "data": {}}}') is None


class FakeGovee:
    """A pretend Govee light on localhost: obeys turn / brightness, answers devStatus."""

    def __init__(self):
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind(("127.0.0.1", 0))
        self.sock.settimeout(0.2)
        self.port = self.sock.getsockname()[1]
        self.on, self.brightness, self.reply_port, self.seen = False, 40, 0, []
        self.running = True
        threading.Thread(target=self.loop, daemon=True).start()

    def loop(self):
        while self.running:
            try:
                raw, addr = self.sock.recvfrom(4096)
            except socket.timeout:
                continue
            msg = json.loads(raw)["msg"]
            self.seen.append(msg["cmd"])
            if msg["cmd"] == "turn":
                self.on = bool(msg["data"]["value"])
            elif msg["cmd"] == "brightness":
                self.brightness = msg["data"]["value"]
            elif msg["cmd"] == "devStatus":
                reply = govee_message("devStatus", {"onOff": int(self.on), "brightness": self.brightness})
                self.sock.sendto(reply, ("127.0.0.1", self.reply_port))


def wait_for(check, timeout=3.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if check():
            return True
        time.sleep(0.02)
    return False


def test_govee_light_end_to_end():
    fake = FakeGovee()
    free = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    free.bind(("127.0.0.1", 0))
    listen_port = free.getsockname()[1]
    free.close()
    fake.reply_port = listen_port

    lights = Lights([LightConfig("desk", "Desk lamp", "govee", ip="127.0.0.1")],
                    control_port=fake.port, listen_port=listen_port)
    assert lights.capabilities == {"lights"}
    assert lights.payload() == {"lights": [{"id": "desk", "name": "Desk lamp", "kind": "light", "on": None}]}
    lights.start()
    try:
        # The light's own report arrives.
        assert wait_for(lambda: lights.payload()["lights"][0]["on"] is False)
        assert lights.payload()["lights"][0]["brightness"] == 40

        lights.handle("desk:toggle")
        assert lights.payload()["lights"][0]["on"] is True          # shown at once
        assert wait_for(lambda: fake.on)                            # and the light got it

        lights.handle("desk:bri:75")
        assert wait_for(lambda: fake.brightness == 75)
        assert lights.payload()["lights"][0]["brightness"] == 75

        lights.handle("desk:toggle")
        assert wait_for(lambda: not fake.on)
        lights.handle("desk:run")          # not a scene: ignored
        lights.handle("nope:toggle")       # unknown light: ignored
        assert not fake.on
    finally:
        lights.stop()
        fake.running = False


def test_apple_lights_run_shortcuts():
    ran = []
    cfgs = [LightConfig("bed", "Bedroom", "apple", on="Bed on", off="Bed off"),
            LightConfig("movie", "Movie time", "apple", shortcut="Movie time"),
            LightConfig("bad", "Bad", "apple")]                          # nothing to run: dropped
    lights = Lights(cfgs, ran.append)
    assert lights.payload() == {"lights": [
        {"id": "bed", "name": "Bedroom", "kind": "light", "on": None},
        {"id": "movie", "name": "Movie time", "kind": "scene"},
    ]}
    lights.handle("bed:toggle")
    lights.handle("bed:toggle")
    lights.handle("movie:run")
    lights.handle("movie:toggle")      # a scene has no on/off: ignored
    lights.handle("bed:bri:50")        # Apple switches aren't dimmable here: ignored
    assert ran == ["Bed on", "Bed off", "Movie time"]
    assert lights.payload()["lights"][0]["on"] is False

    # Not on a Mac: Apple lights are left out, and with nothing left there is no Lights tab.
    assert Lights(cfgs, None).capabilities == set()


def test_config_sections(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_GITHUB_TOKEN", "ghp_x")
    monkeypatch.setenv("BUREAU_TOKEN", "t")
    path = tmp_path / "config.toml"
    path.write_text('[github]\nrepos = ["me/app"]\n'
                    '[[lights]]\nid = "desk"\nname = "Desk"\nkind = "govee"\nip = "10.0.0.5"\n'
                    '[[lights]]\nid = "m"\nkind = "apple"\nshortcut = "Movie"\n', encoding="utf-8")
    cfg = config.load(path)
    assert cfg.github == GithubConfig(token="ghp_x", repos=["me/app"])
    assert [(x.id, x.name, x.kind) for x in cfg.lights] == [("desk", "Desk", "govee"), ("m", "m", "apple")]
    path.write_text("", encoding="utf-8")
    assert config.load(path).github.token == "" and config.load(path).lights == []
