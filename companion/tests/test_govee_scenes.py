"""Govee scenes through the cloud API: parsing, picking, the HTTP call and the Lights wiring.
No real network: a fake opener stands in for Govee."""

import io
import json
import urllib.error

import pytest

from bureau import config
from bureau.providers.base import ActionError
from bureau.providers.common import lights as lights_mod
from bureau.providers.common.govee_cloud import API, GoveeCloud, Scene, parse_scenes, pick_scenes
from bureau.providers.common.lights import SCENES_REFRESH_S, SCENES_RETRY_S, LightConfig, Lights, govee_message
from bureau.tools.mock_board import check_lights


def reply(instance, *options):
    return {"code": 200, "msg": "success", "payload": {"sku": "H6008", "device": "AA:BB", "capabilities": [
        {"type": "devices.capabilities.dynamic_scene", "instance": instance,
         "parameters": {"dataType": "ENUM", "options": list(options)}}]}}


def opt(name, value):
    return {"name": name, "value": value}


def test_parse_scenes_keeps_only_usable_options():
    raw = reply("lightScene", opt("Sunrise", {"id": 3853, "paramId": 4280}), opt(" Aurora ", 12),
                opt("", 1), opt(None, 1), opt("Bool", True), opt("Text", "x"), "junk")
    raw["payload"]["capabilities"].append({"type": "devices.capabilities.on_off", "instance": "powerSwitch",
                                           "parameters": {"options": [opt("on", 1)]}})
    raw["payload"]["capabilities"].append({"type": "devices.capabilities.dynamic_scene", "instance": "snapshot",
                                           "parameters": {"options": [opt("Snap", 1)]}})
    assert parse_scenes(raw) == [Scene("Sunrise", "lightScene", {"id": 3853, "paramId": 4280}),
                                 Scene("Aurora", "lightScene", 12)]
    for junk in (None, [], {"payload": None}, {"payload": {"capabilities": "x"}},
                 {"payload": {"capabilities": [{"type": "devices.capabilities.dynamic_scene",
                                                "instance": "lightScene", "parameters": "x"}]}}):
        assert parse_scenes(junk) == []


def test_pick_scenes_by_name_else_diy_first():
    light = [Scene(f"L{k}", "lightScene", k) for k in range(10)]
    diy = [Scene("Mine", "diyScene", 99), Scene("L3", "diyScene", 98)]
    assert pick_scenes(light + diy, []) == (diy + light)[:8]
    # Named: in the config's order, without regard to case, a DIY scene before Govee's of the same
    # name, missing and repeated names skipped.
    assert pick_scenes(light + diy, ["l3", "nope", "MINE", "L3", "L0"]) == [diy[1], diy[0], light[0]]
    assert pick_scenes(light, [f"L{k}" for k in range(10)]) == light[:8]


class FakeResponse(io.BytesIO):
    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


def test_cloud_call_sends_the_key_and_reads_errors():
    seen = []

    def opener(req, timeout):
        seen.append((req.full_url, req.get_method(), req.get_header("Govee-api-key"), json.loads(req.data), timeout))
        return FakeResponse(json.dumps(reply("diyScene", opt("Mine", 7))).encode())

    cloud = GoveeCloud("k-123", opener)
    assert cloud.scenes("H6008", "AA:BB") == [Scene("Mine", "diyScene", 7), Scene("Mine", "diyScene", 7)]
    url, method, key, body, timeout = seen[0]
    assert url == API + "/device/diy-scenes" and method == "POST" and key == "k-123" and timeout <= 9
    assert body["payload"] == {"sku": "H6008", "device": "AA:BB"} and body["requestId"]
    assert seen[1][0] == API + "/device/scenes"

    cloud.run_scene("H6008", "AA:BB", Scene("Sunrise", "lightScene", {"id": 1, "paramId": 2}))
    assert seen[2][0] == API + "/device/control"
    assert seen[2][3]["payload"]["capability"] == {"type": "devices.capabilities.dynamic_scene",
                                                   "instance": "lightScene", "value": {"id": 1, "paramId": 2}}

    def http_error(code):
        def opener(req, timeout):
            raise urllib.error.HTTPError(req.full_url, code, "no", {}, None)
        return opener

    for code, reason in ((429, "too soon"), (401, "permission denied"), (403, "permission denied"), (500, "failed")):
        with pytest.raises(ActionError, match=reason):
            GoveeCloud("k", http_error(code)).run_scene("H", "D", Scene("S", "lightScene", 1))
    # Govee also answers HTTP 200 with its own code in the body.
    refused = lambda req, timeout: FakeResponse(b'{"code": 400, "msg": "Parameter value out of range"}')
    with pytest.raises(ActionError, match="failed"):
        GoveeCloud("k", refused).run_scene("H", "D", Scene("S", "lightScene", 1))


class FakeCloud:
    def __init__(self, scenes):
        self.available, self.ran, self.calls, self.fail = scenes, [], [], False

    def scenes(self, sku, device):
        self.calls.append((sku, device))
        if self.fail:
            raise OSError("network down")
        return self.available

    def run_scene(self, sku, device, scene):
        self.ran.append((sku, device, scene))


def make_lights(cloud, **cfg):
    # The desk light's address is known (given with its device id): scenes are about its model.
    return Lights([LightConfig("desk", "Desk", "govee", device="AA:BB", ip="10.0.0.5", **cfg),
                   LightConfig("strip", "Strip", "govee", ip="10.0.0.6")], control_port=9, cloud=cloud)


def test_scenes_need_the_model_then_reach_the_board():
    available = [Scene("Sunrise", "lightScene", {"id": 1, "paramId": 2}), Scene("Mine", "diyScene", 7)]
    cloud = FakeCloud(available)
    lights = make_lights(cloud)
    lights.govee.fetch_scenes(0.0)
    assert cloud.calls == []                       # the model isn't known yet: nothing to ask for
    # The scan answer names the model.
    lights.govee.received(govee_message("scan", {"device": "aa:bb", "sku": "H6008"}), "10.0.0.5")
    lights.govee.fetch_scenes(0.0)
    assert cloud.calls == [("H6008", "AA:BB")]     # the strip (no device id) is never asked about
    desk = lights.payload()["lights"][0]
    sunrise, mine = available
    assert desk["scenes"] == [{"id": mine.sid, "name": "Mine"}, {"id": sunrise.sid, "name": "Sunrise"}]
    assert "scenes" not in lights.payload()["lights"][1]
    assert check_lights(lights.payload()) == []

    assert lights.handle(f"desk:scene:{sunrise.sid}") is None
    assert cloud.ran == [("H6008", "AA:BB", sunrise)]
    for bad in ("desk:scene:s0", "desk:scene:x1", "desk:scene:", f"desk:scene:{sunrise.sid}x",
                f"strip:scene:{sunrise.sid}"):
        with pytest.raises(ActionError, match="unknown id"):
            lights.handle(bad)
    assert len(cloud.ran) == 1

    # A refresh that reorders or replaces the list: the board's old ids name the same scenes,
    # and an id for a scene that is gone is refused rather than starting another one.
    cloud.available = [Scene("Aurora", "lightScene", {"id": 5, "paramId": 6}), sunrise]
    lights.govee.fetch_scenes(SCENES_REFRESH_S)
    assert lights.handle(f"desk:scene:{sunrise.sid}") is None and cloud.ran[-1][2] == sunrise
    with pytest.raises(ActionError, match="unknown id"):
        lights.handle(f"desk:scene:{mine.sid}")
    cloud.available = available
    lights.govee.fetch_scenes(2 * SCENES_REFRESH_S)
    calls = len(cloud.calls)

    lights.govee.fetch_scenes(3 * SCENES_REFRESH_S - 1)
    assert len(cloud.calls) == calls               # not due yet
    cloud.fail = True
    lights.govee.fetch_scenes(3 * SCENES_REFRESH_S)
    assert len(cloud.calls) == calls + 1 and lights.payload()["lights"][0]["scenes"]   # a failure keeps the list
    lights.govee.fetch_scenes(3 * SCENES_REFRESH_S + SCENES_RETRY_S - 1)
    assert len(cloud.calls) == calls + 1           # and waits before trying again
    cloud.fail = False
    lights.govee.fetch_scenes(3 * SCENES_REFRESH_S + SCENES_RETRY_S)
    assert len(cloud.calls) == calls + 2


def test_configured_model_and_scene_names():
    available = [Scene(n, "lightScene", k) for k, n in enumerate(("Sunrise", "Aurora", "Movie"))]
    cloud = FakeCloud(available)
    lights = make_lights(cloud, sku="H6076", scenes=("movie", "Sunrise", "Gone"))
    lights.govee.fetch_scenes(0.0)
    assert cloud.calls == [("H6076", "AA:BB")]
    assert [s["name"] for s in lights.payload()["lights"][0]["scenes"]] == ["Movie", "Sunrise"]


def test_a_scene_govee_refuses_is_reported():
    cloud = FakeCloud([Scene("Sunrise", "lightScene", 1)])

    def refuse(*args):
        raise ActionError("too soon")

    cloud.run_scene = refuse
    lights = make_lights(cloud, sku="H6008")
    lights.govee.fetch_scenes(0.0)
    with pytest.raises(ActionError, match="too soon"):
        lights.handle(f"desk:scene:{Scene('Sunrise', 'lightScene', 1).sid}")


def test_scene_ids_are_stable_and_fit_the_board():
    a = Scene("Sunrise", "lightScene", {"paramId": 2, "id": 1})
    assert a.sid == Scene("Renamed", "lightScene", {"id": 1, "paramId": 2}).sid   # by what it runs, not its name
    assert a.sid != Scene("Sunrise", "diyScene", {"id": 1, "paramId": 2}).sid
    assert a.sid != Scene("Sunrise", "lightScene", {"id": 1, "paramId": 3}).sid
    assert len(a.sid) == 7 and a.sid.isascii() and a.sid.isalnum()               # the board's 1-7 characters


def test_no_key_no_scene_fetcher(monkeypatch):
    started = []
    monkeypatch.setattr(lights_mod.threading, "Thread", lambda target, **kwargs: type(
        "T", (), {"start": lambda self: started.append(target.__name__)})())
    lights = Lights([LightConfig("desk", "Desk", "govee", device="AA:BB")], listen_port=0)
    lights.start()
    lights.stop()
    assert "_scene_loop" not in started
    lights = Lights([LightConfig("desk", "Desk", "govee", device="AA:BB")], listen_port=0, cloud=FakeCloud([]))
    lights.start()
    lights.stop()
    assert "_scene_loop" in started


def test_govee_key_is_read_only_for_govee_lights(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_GOVEE_KEY", "gk-secret")
    path = tmp_path / "config.toml"
    path.write_text('[[lights]]\nid = "bed"\nkind = "apple"\non = "a"\noff = "b"\n', encoding="utf-8")
    assert config.load(path).govee_api_key == ""
    path.write_text('[[lights]]\nid = "desk"\nkind = "govee"\ndevice = "AA:BB"\nsku = "H6008"\n'
                    'scenes = "Sunrise"\n', encoding="utf-8")
    cfg = config.load(path)
    assert cfg.govee_api_key == "gk-secret" and "gk-secret" in config.secrets(cfg)
    assert config.secret_sources(cfg)["Govee API key"] == ("gk-secret", "$BUREAU_GOVEE_KEY")
    assert cfg.lights[0].sku == "H6008" and cfg.lights[0].scenes == ("Sunrise",)


def test_check_lights_colour_and_scene_fields():
    ok = {"id": "a", "kind": "light", "on": True, "can_color": True, "color": "#ff7a00",
          "scenes": [{"id": "s0", "name": "Sunrise"}]}
    assert check_lights({"lights": [ok]}) == []
    assert check_lights({"lights": [{"id": "a", "kind": "light", "on": True, "kelvin": 2700}]}) == []
    for bad in ({"color": "FF7A00"}, {"color": "#FF7A0"}, {"kelvin": 1999}, {"kelvin": 2700.5},
                {"color": "#FF7A00", "kelvin": 2700}, {"can_color": 1}, {"scenes": {}},
                {"scenes": [{"id": "toolong1", "name": "x"}]}, {"scenes": [{"id": "s0"}]},
                {"color": "#FF7A00\n"}, {"scenes": [{"id": "s0\n", "name": "x"}]},
                {"scenes": [{"id": f"s{k}", "name": "x"} for k in range(9)]}):
        assert check_lights({"lights": [{"id": "a", "kind": "light", "on": True, **bad}]}), bad
    assert check_lights({"lights": [{"id": "m", "kind": "scene", "scenes": []}]})
