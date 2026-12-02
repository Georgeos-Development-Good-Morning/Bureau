"""GitHub parsing and light control, with samples and a fake light (no real network)."""

import json
import os
import socket
import threading
import time
import tomllib

import pytest

from bureau import config
from bureau.providers.base import ActionError
from bureau.providers.common.github import Github, GithubConfig, parse_ci, parse_contributions
from bureau.govee_setup import add_lights, make_id
from bureau.providers.common import lights as lights_mod
from bureau.providers.common.lights import (SEARCH_S, STALE_S, LightConfig, Lights, govee_message, govee_scan,
                                            local_ipv4s, parse_govee_scan, parse_govee_status, send_scan)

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
        with pytest.raises(ValueError):        # unknown is not zero contributions (see test_review_fixes)
            parse_contributions(junk)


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
    assert parse_govee_status(status) == {"on": True, "brightness": 80, "color": (1, 2, 3)}
    white = govee_message("devStatus", {"onOff": 0, "brightness": 5, "color": {"r": 0, "g": 0, "b": 0},
                                        "colorTemInKelvin": 2700})
    assert parse_govee_status(white) == {"on": False, "brightness": 5, "kelvin": 2700}
    assert parse_govee_status(govee_message("scan", {})) is None
    assert parse_govee_status(b"not json") is None
    assert parse_govee_status(b'{"msg": {"cmd": "devStatus", "data": {}}}') is None


class FakeGovee:
    """A pretend Govee light on localhost: obeys turn / brightness / colorwc, answers devStatus."""

    def __init__(self, device="1F:80:C5:32:32:36:72:4E"):
        self.device = device
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind(("127.0.0.1", 0))
        self.sock.settimeout(0.2)
        self.port = self.sock.getsockname()[1]
        self.on, self.brightness, self.reply_port, self.seen = False, 40, 0, []
        self.color, self.kelvin = (255, 255, 255), 0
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
            elif msg["cmd"] == "colorwc":
                c = msg["data"]["color"]
                self.color, self.kelvin = (c["r"], c["g"], c["b"]), msg["data"]["colorTemInKelvin"]
            elif msg["cmd"] == "devStatus":
                self.report()
            elif msg["cmd"] == "scan":
                # Real lights report their own address; the companion must ignore it.
                reply = govee_message("scan", {"ip": "203.0.113.9", "device": self.device, "sku": "H6008"})
                self.sock.sendto(reply, ("127.0.0.1", self.reply_port))

    def report(self):
        r, g, b = self.color
        reply = govee_message("devStatus", {"onOff": int(self.on), "brightness": self.brightness,
                                            "color": {"r": r, "g": g, "b": b},
                                            "colorTemInKelvin": self.kelvin})
        self.sock.sendto(reply, ("127.0.0.1", self.reply_port))


def wait_for(check, timeout=3.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if check():
            return True
        time.sleep(0.02)
    return False


def test_govee_light_end_to_end(monkeypatch):
    monkeypatch.setattr(lights_mod, "POLL_S", 60)
    fake = FakeGovee()
    free = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    free.bind(("127.0.0.1", 0))
    listen_port = free.getsockname()[1]
    free.close()
    fake.reply_port = listen_port

    lights = Lights([LightConfig("desk", "Desk lamp", "govee", ip="127.0.0.1")],
                    control_port=fake.port, listen_port=listen_port)
    assert lights.capabilities == {"lights"}
    assert lights.payload() == {"lights": [{"id": "desk", "name": "Desk lamp", "kind": "light", "on": None,
                                            "can_on_off": True, "can_color": True, "link": "searching"}]}
    lights.start()
    try:
        # The light's own report arrives.
        assert wait_for(lambda: lights.payload()["lights"][0]["on"] is False)
        assert lights.payload()["lights"][0]["brightness"] == 40

        lights.handle("desk:toggle")
        assert wait_for(lambda: fake.on)
        assert lights.payload()["lights"][0]["on"] is False
        fake.report()
        assert wait_for(lambda: lights.payload()["lights"][0]["on"] is True)

        lights.handle("desk:bri:75")
        assert wait_for(lambda: fake.brightness == 75)
        assert lights.payload()["lights"][0]["brightness"] == 40
        fake.report()
        assert wait_for(lambda: lights.payload()["lights"][0]["brightness"] == 75)

        lights.handle("desk:toggle")
        assert wait_for(lambda: not fake.on)
        assert lights.handle("desk:on") is None
        assert wait_for(lambda: fake.on)
        assert lights.handle("desk:on") is None            # on means on, not "switch"
        assert lights.handle("desk:off") is None
        assert wait_for(lambda: not fake.on)
        assert lights.handle("desk:off:now") == "failed"      # no arguments
        lights.handle("desk:run")          # not a scene: ignored
        lights.handle("nope:toggle")       # unknown light: ignored
        assert not fake.on
    finally:
        lights.stop()
        fake.running = False


def test_govee_colour_and_white_end_to_end(monkeypatch):
    monkeypatch.setattr(lights_mod, "POLL_S", 60)
    fake = FakeGovee()
    fake.reply_port = free_udp_port()
    lights = Lights([LightConfig("desk", "Desk lamp", "govee", ip="127.0.0.1")],
                    control_port=fake.port, listen_port=fake.reply_port)
    lights.start()
    try:
        item = lambda: lights.payload()["lights"][0]
        assert wait_for(lambda: item()["on"] is False)
        assert item()["color"] == "#FFFFFF" and "kelvin" not in item()

        # A colour sent to a light that is off turns it on first (Govee ignores colours while off).
        assert lights.handle("desk:rgb:ff7a00") is None
        assert wait_for(lambda: fake.color == (255, 122, 0) and fake.kelvin == 0)
        assert fake.on and fake.seen.index("turn") < fake.seen.index("colorwc")
        assert item()["color"] == "#FFFFFF" and item()["on"] is False
        fake.report()
        assert wait_for(lambda: item()["color"] == "#FF7A00" and item()["on"] is True)

        assert lights.handle("desk:ct:2700") is None
        assert wait_for(lambda: fake.kelvin == 2700)
        assert item()["color"] == "#FF7A00" and "kelvin" not in item()
        fake.report()
        assert wait_for(lambda: item().get("kelvin") == 2700 and "color" not in item())

        sent = len(fake.seen)
        for bad in ("desk:rgb:GG0000", "desk:rgb:FF7A0", "desk:rgb:#FF7A00", "desk:ct:1999", "desk:ct:9001",
                    "desk:ct:²⁷⁰⁰", "desk:ct:"):
            assert lights.handle(bad) == "failed", bad
        with pytest.raises(ActionError, match="not configured"):   # no scenes without a Govee key
            lights.handle("desk:scene:s1a2b3c")
        time.sleep(0.1)
        assert all(cmd == "devStatus" for cmd in fake.seen[sent:])         # none of them sent anything
    finally:
        lights.stop()
        fake.running = False


def free_udp_port():
    free = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    free.bind(("127.0.0.1", 0))
    port = free.getsockname()[1]
    free.close()
    return port


def test_govee_scan_replies():
    raw = govee_message("scan", {"ip": "10.0.0.7", "device": " 1f:80:c5:32:32:36:72:4e ", "sku": "H6008"})
    assert parse_govee_scan(raw) == {"device": "1F:80:C5:32:32:36:72:4E", "model": "H6008"}
    assert parse_govee_scan(govee_message("devStatus", {"onOff": 1})) is None
    assert parse_govee_scan(govee_message("scan", {"ip": "10.0.0.7"})) is None      # no device id
    assert parse_govee_scan(govee_message("scan", {"device": "x" * 100})) is None
    assert parse_govee_scan(b'{"msg": {"cmd": "scan", "data": []}}') is None
    assert parse_govee_scan(b"\xff") is None


def test_govee_light_found_by_device_id():
    fake = FakeGovee()
    fake.reply_port = listen_port = free_udp_port()
    # Set up by device id in another spelling, with no address: the companion finds it.
    lights = Lights([LightConfig("desk", "Desk lamp", "govee", device="1f-80-c5-32-32-36-72-4e")],
                    control_port=fake.port, listen_port=listen_port, scan_addr=("127.0.0.1", fake.port))
    assert lights.capabilities == {"lights"}
    assert lights.handle("desk:toggle") == "not found"       # not found yet: nothing sent
    assert lights.handle("nope:toggle") == "unknown id"
    assert lights.payload()["lights"][0]["on"] is None
    lights.start()
    try:
        assert wait_for(lambda: lights.govee.ip("desk") == "127.0.0.1")   # where the answer came from
        assert wait_for(lambda: lights.payload()["lights"][0]["on"] is False)
        assert lights.handle("desk:toggle") is None
        assert wait_for(lambda: fake.on)
        assert "scan" in fake.seen
    finally:
        lights.stop()
        fake.running = False


def test_govee_light_follows_a_new_address():
    lights = Lights([LightConfig("desk", "Desk", "govee", ip="10.0.0.5", device="AA:BB"),
                     LightConfig("fixed", "Fixed", "govee", ip="10.0.0.6")], control_port=9)
    assert lights.govee.ip("desk") == "10.0.0.5"                   # the given address is the first guess
    lights.govee.received(govee_message("scan", {"device": "aa:bb", "ip": "1.2.3.4"}), "10.0.0.42")
    assert lights.govee.ip("desk") == "10.0.0.42"
    lights.govee.received(govee_message("devStatus", {"onOff": 1, "brightness": 30}), "10.0.0.42")
    assert lights.payload()["lights"][0]["on"] is True
    lights.govee.received(govee_message("devStatus", {"onOff": 1, "brightness": 30}), "10.0.0.5")
    assert lights.payload()["lights"][1]["on"] is None       # an old address means nothing now
    # A light set up by address only never moves.
    lights.govee.received(govee_message("scan", {"device": "CC:DD"}), "10.0.0.99")
    assert lights.govee.ip("fixed") == "10.0.0.6"


class Clock:
    """Stands in for time.monotonic, so a test can let time pass."""

    def __init__(self, t=1000.0):
        self.t = t

    def __call__(self):
        return self.t


def test_govee_link_searching_then_unreachable(monkeypatch):
    clock = Clock()
    monkeypatch.setattr(lights_mod.time, "monotonic", clock)
    sent = []
    lights = Lights([LightConfig("desk", "Desk", "govee", ip="10.0.0.5"),
                     LightConfig("tv", "TV", "govee", device="AA:BB"),
                     LightConfig("bed", "Bed", "apple", on="a", off="b")], lambda _: None, listen_port=0,
                    sendto=lambda payload, addr: sent.append((addr[0], json.loads(payload)["msg"]["cmd"])))
    def links():
        return [x.get("link") for x in lights.payload()["lights"]]
    assert links() == ["searching", "searching", None]       # just started; Apple lights never have one
    clock.t += SEARCH_S + 1
    assert links() == ["unreachable", "unreachable", None]
    # It answers: back to normal, with its state.
    lights.govee.received(govee_message("devStatus", {"onOff": 1, "brightness": 60}), "10.0.0.5")
    item = lights.payload()["lights"][0]
    assert "link" not in item and item["on"] is True and item["brightness"] == 60
    # It goes quiet: unreachable, and a tap doesn't make it look reachable again.
    clock.t += STALE_S + 1
    assert links()[0] == "unreachable"
    assert lights.handle("desk:toggle") is None              # still sent, in case it hears it
    assert sent == [("10.0.0.5", "turn")]
    assert links()[0] == "unreachable" and lights.payload()["lights"][0]["on"] is None
    # A light that has only just gone quiet is never "searching" again, even right after a (re)start.
    monkeypatch.setattr(lights_mod.threading, "Thread", lambda **kwargs: type(
        "T", (), {"start": lambda self: None})())
    lights.start()
    lights.stop()
    assert links()[:2] == ["unreachable", "searching"]       # the one never heard from is looked for again


def test_govee_scans_often_only_while_a_light_is_missing(monkeypatch):
    clock = Clock()
    monkeypatch.setattr(lights_mod.time, "monotonic", clock)
    lan = Lights([LightConfig("desk", "Desk", "govee", device="AA:BB")], sendto=lambda payload, addr: None).govee
    assert lan.scan_if_due(1000.0)
    assert not lan.scan_if_due(1005.0) and lan.scan_if_due(1016.0)             # missing: every 15 s
    clock.t = 2000.0
    lan.received(govee_message("scan", {"device": "AA:BB"}), "10.0.0.2")
    lan.received(govee_message("devStatus", {"onOff": 0, "brightness": 5}), "10.0.0.2")
    assert lan.scan_if_due(2000.0)
    assert not lan.scan_if_due(2016.0) and lan.scan_if_due(2301.0)             # answering: every 5 min
    # Lights set up by address only: no scanning at all.
    assert not Lights([LightConfig("d", "D", "govee", ip="10.0.0.3")]).govee.scan_if_due(1e9)


def test_govee_scan_command_finds_lights():
    fake = FakeGovee(device="AA:BB:CC")
    fake.reply_port = listen_port = free_udp_port()
    try:
        found = govee_scan(timeout=1.0, scan_addr=("127.0.0.1", fake.port), listen_port=listen_port)
    finally:
        fake.running = False
    assert found == [{"ip": "127.0.0.1", "device": "AA:BB:CC", "model": "H6008"}]


def test_govee_add_writes_config(tmp_path):
    path = tmp_path / "sub" / "config.toml"
    found = [{"ip": "10.0.0.2", "device": "AA:01", "model": "H6008"},
             {"ip": "10.0.0.3", "device": "AA:02", "model": "H6159"},
             {"ip": "10.0.0.4", "device": "AA:03", "model": "H6008"}]
    names = iter(["Desk lamp", "", 'Shelf "strip"\nTV'])
    out = []
    assert add_lights(found, path, ask=lambda _: next(names), out=out.append) == 2
    if os.name == "posix":
        assert path.stat().st_mode & 0o077 == 0                  # owner-only, like `bureau init`
    cfg = tomllib.loads(path.read_text(encoding="utf-8"))
    assert cfg["lights"] == [
        {"id": "desk-lamp", "name": "Desk lamp", "kind": "govee", "device": "AA:01"},
        {"id": "shelf-strip-tv", "name": 'Shelf "strip"\nTV', "kind": "govee", "device": "AA:03"},
    ]
    # Run again: known lights are skipped, a light set up by address gets a hint,
    # and what was there is kept as it was.
    before = path.read_text(encoding="utf-8")
    path.write_text("[board]\nhost = \"x\"   # mine\n\n" + before
                    + '\n[[lights]]\nid = "old"\nkind = "govee"\nip = "10.0.0.3"\n', encoding="utf-8")
    kept = path.read_text(encoding="utf-8")
    out.clear()
    asked = []
    found.append({"ip": "10.0.0.5", "device": "AA:04", "model": "H7000"})
    assert add_lights(found, path, ask=lambda q: asked.append(q) or "Desk lamp", out=out.append) == 1
    assert len(asked) == 1 and "10.0.0.5" in asked[0]
    assert any("already set up as 'desk-lamp'" in line for line in out)
    assert any("'old' by address" in line and 'device = "AA:02"' in line for line in out)
    text = path.read_text(encoding="utf-8")
    assert text.startswith(kept)
    assert tomllib.loads(text)["lights"][-1] == {"id": "desk-lamp-2", "name": "Desk lamp",
                                                 "kind": "govee", "device": "AA:04"}
    assert config.load(path).lights[-1].device == "AA:04"


def test_govee_add_limits_and_bad_files(tmp_path):
    path = tmp_path / "config.toml"
    out = []
    assert add_lights([], path, out=out.append) == 0 and "LAN Control" in out[0]
    assert not path.exists()
    path.write_text("[[lights]\n", encoding="utf-8")
    assert add_lights([{"ip": "1", "device": "A", "model": "M"}], path, ask=lambda _: "x", out=out.append) == 0
    assert path.read_text(encoding="utf-8") == "[[lights]\n"            # broken file left alone
    path.write_text("".join(f'[[lights]]\nid = "a{i}"\nkind = "apple"\nshortcut = "s"\n' for i in range(6)),
                    encoding="utf-8")
    assert add_lights([{"ip": "1", "device": "A", "model": "M"}], path, ask=lambda _: "x", out=out.append) == 0
    assert "up to 6 lights" in out[-2]
    # A long name is cut to what the board keeps (31 bytes), never mid-character.
    path.write_text("", encoding="utf-8")
    add_lights([{"ip": "1", "device": "A", "model": "M"}], path, ask=lambda _: "é" * 40, out=out.append)
    assert tomllib.loads(path.read_text(encoding="utf-8"))["lights"][0]["name"] == "é" * 15
    assert make_id("!!!", set()) == "light" and make_id("Desk", {"desk"}) == "desk-2"


def test_apple_lights_run_shortcuts():
    ran = []
    cfgs = [LightConfig("bed", "Bedroom", "apple", on="Bed on", off="Bed off"),
            LightConfig("movie", "Movie time", "apple", shortcut="Movie time"),
            LightConfig("bad", "Bad", "apple")]                          # nothing to run: dropped
    lights = Lights(cfgs, ran.append)
    expected = {"lights": [
        {"id": "bed", "name": "Bedroom", "kind": "light", "on": None, "can_on_off": True},
        {"id": "movie", "name": "Movie time", "kind": "scene"},
    ]}
    assert lights.payload() == expected
    lights.handle("bed:toggle")
    lights.handle("bed:toggle")
    lights.handle("movie:run")
    lights.handle("movie:toggle")      # a scene has no on/off: ignored
    assert lights.handle("movie:on") == "failed"
    lights.handle("bed:bri:50")        # Apple switches aren't dimmable here: ignored
    lights.handle("bed:off")
    lights.handle("bed:off")           # off twice is off twice, not off then on
    lights.handle("bed:on")
    assert ran == ["Bed on", "Bed off", "Movie time", "Bed off", "Bed off", "Bed on"]
    # What was last sent is never shown as the light's state: Bureau can't know it.
    assert lights.payload() == expected
    lights.handle("bed:toggle")        # an older board's toggle runs the other shortcut
    assert ran[-1] == "Bed off"

    # Not on a Mac: Apple lights are left out, and with nothing left there is no Lights tab.
    assert Lights(cfgs, None).capabilities == set()


def test_config_sections(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_GITHUB_TOKEN", "ghp_x")
    monkeypatch.setenv("BUREAU_TOKEN", "t")
    path = tmp_path / "config.toml"
    path.write_text('[github]\nrepos = ["me/app"]\n'
                    '[[lights]]\nid = "desk"\nname = "Desk"\nkind = "govee"\nip = "10.0.0.5"\n'
                    '[[lights]]\nid = "tv"\nkind = "govee"\ndevice = "AA:BB"\n'
                    '[[lights]]\nid = "m"\nkind = "apple"\nshortcut = "Movie"\n', encoding="utf-8")
    cfg = config.load(path)
    assert cfg.github == GithubConfig(token="ghp_x", repos=["me/app"])
    assert [(x.id, x.name, x.kind) for x in cfg.lights] == [("desk", "Desk", "govee"), ("tv", "tv", "govee"),
                                                             ("m", "m", "apple")]
    assert (cfg.lights[0].ip, cfg.lights[1].device) == ("10.0.0.5", "AA:BB")
    path.write_text("", encoding="utf-8")
    assert config.load(path).github.token == "" and config.load(path).lights == []


class _RecordingSocket:
    def __init__(self):
        self.iface = None
        self.sent = []

    def setsockopt(self, level, opt, value):
        if opt == socket.IP_MULTICAST_IF:
            self.iface = socket.inet_ntoa(value)

    def sendto(self, payload, addr):
        self.sent.append((self.iface, addr))


def test_govee_scan_goes_out_every_adapter(monkeypatch):
    # A VPN adapter (e.g. Tailscale) can win the OS's multicast choice; ask through each address.
    monkeypatch.setattr(lights_mod, "local_ipv4s", lambda: ["100.64.0.9", "192.168.1.20"])
    sock = _RecordingSocket()
    assert send_scan(sock, ("239.255.255.250", 4001)) == 2
    assert sock.sent == [("100.64.0.9", ("239.255.255.250", 4001)), ("192.168.1.20", ("239.255.255.250", 4001))]
    assert sock.iface == "0.0.0.0"                      # left on the OS's choice afterwards
    # No usable address: one plain send. A unicast scan address: one plain send, no adapter loop.
    monkeypatch.setattr(lights_mod, "local_ipv4s", lambda: [])
    assert send_scan(_RecordingSocket(), ("239.255.255.250", 4001)) == 1
    monkeypatch.setattr(lights_mod, "local_ipv4s", lambda: ["192.168.1.20"])
    sock = _RecordingSocket()
    assert send_scan(sock, ("127.0.0.1", 4001)) == 1 and sock.sent == [(None, ("127.0.0.1", 4001))]


def test_local_ipv4s_keeps_only_home_network_addresses(monkeypatch):
    # The scan must never go out a VPN (Tailscale 100.64/10), public, loopback or link-local address.
    infos = [(socket.AF_INET, 0, 0, "", (a, 0)) for a in
             ("127.0.0.1", "169.254.3.4", "100.64.0.7", "8.8.8.8", "192.168.1.20", "10.1.2.3", "172.20.0.5")]
    monkeypatch.setattr(lights_mod.socket, "getaddrinfo", lambda *a, **k: infos)
    found = set(local_ipv4s(max_age=0))
    assert {"192.168.1.20", "10.1.2.3", "172.20.0.5"} <= found
    assert not {"127.0.0.1", "169.254.3.4", "100.64.0.7", "8.8.8.8"} & found


def test_local_ipv4s_is_cached(monkeypatch):
    calls = []
    monkeypatch.setattr(lights_mod, "_find_local_ipv4s", lambda: calls.append(1) or ["192.168.1.20"])
    local_ipv4s(max_age=0)
    assert local_ipv4s() == ["192.168.1.20"] and local_ipv4s() == ["192.168.1.20"]
    assert len(calls) == 1                     # one lookup a minute, not one per scan
