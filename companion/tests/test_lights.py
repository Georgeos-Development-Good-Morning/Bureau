"""`Lights` across its kinds of light: the action grammar, and the same answers from every kind.

What each kind does with a tap is in test_github_lights.py (Govee over the LAN, Apple
Home), test_govee_ble.py (Bluetooth) and test_govee_scenes.py (cloud scenes).
"""

import json

import pytest

from bureau.providers.common import govee_ble as gb
from bureau.providers.common.lights import MAX_LIGHTS, LightConfig, Lights, Tap, parse_tap
from bureau.tools.mock_board import check_lights


@pytest.mark.parametrize("rest,tap", [
    ("toggle", Tap("toggle")), ("on", Tap("on")), ("off", Tap("off")), ("run", Tap("run")),
    ("bri:40", Tap("bri", 40)), ("bri:0", Tap("bri", 1)), ("bri:999", Tap("bri", 100)),     # clamped to 1-100
    ("rgb:ff7a00", Tap("rgb", (255, 122, 0))), ("rgb:FF7A00", Tap("rgb", (255, 122, 0))),
    ("ct:2000", Tap("ct", 2000)), ("ct:9000", Tap("ct", 9000)),
    ("scene:s1a2b3c", Tap("scene", "s1a2b3c")), ("scene:", Tap("scene", "")),
])
def test_what_the_board_can_ask_a_light(rest, tap):
    assert parse_tap(rest) == tap


@pytest.mark.parametrize("rest", [
    "", "dance", "off:now", "toggle:1", "bri:", "bri:1000", "bri:-1", "bri:4.5", "bri:²", "bri:٣",
    "rgb:GG0000", "rgb:FF7A0", "rgb:#FF7A00", "rgb:", "ct:1999", "ct:9001", "ct:", "ct:²⁷⁰⁰", "ct:270000",
])
def test_what_it_cannot(rest):
    assert parse_tap(rest) is None


class Link:
    """Stands in for the Bluetooth link: every frame is acknowledged."""

    def exchange(self, address, frames):
        return [gb.frame(gb.WRITE, f[1]) for f in frames]

    def start(self):
        pass

    def stop(self):
        pass


def one_of_each():
    sent, ran = [], []
    lights = Lights([LightConfig("desk", "Desk", "govee", ip="10.0.0.5"),
                     LightConfig("tv", "TV", "govee", device="AA:BB"),           # its address isn't known yet
                     LightConfig("strip", "Strip", "govee-ble", address="A4:C1:38:12:34:56", sku="H6102"),
                     LightConfig("bed", "Bed", "apple", on="Bed on", off="Bed off"),
                     LightConfig("movie", "Movie", "apple", shortcut="Movie")],
                    ran.append, ble=Link(),
                    sendto=lambda payload, addr: sent.append((addr[0], json.loads(payload)["msg"]["cmd"])))
    return lights, sent, ran


def test_every_kind_answers_the_board_in_the_same_words():
    lights, sent, ran = one_of_each()
    assert {kind: type(k).__name__ for kind, k in lights.kinds.items()} == {
        "govee": "GoveeLan", "govee-ble": "GoveeBle", "apple": "AppleHome"}
    answers = {action: lights.handle(action) for action in (
        "desk:on", "desk:bri:40", "desk:run", "desk:bri:x",
        "tv:on", "tv:dance",
        "strip:on", "strip:rgb:00ff00", "strip:run", "strip:ct:1",
        "bed:on", "bed:off", "bed:bri:40", "bed:run",
        "movie:run", "movie:on", "movie:scene:x",
        "nope:on", ":on", "", "desk",
    )}
    assert answers == {
        "desk:on": None, "desk:bri:40": None, "desk:run": "failed", "desk:bri:x": "failed",
        "tv:on": "not found", "tv:dance": "not found",              # nothing can reach it: said first
        "strip:on": None, "strip:rgb:00ff00": None, "strip:run": "failed", "strip:ct:1": "failed",
        "bed:on": None, "bed:off": None, "bed:bri:40": "failed", "bed:run": "failed",
        "movie:run": None, "movie:on": "failed", "movie:scene:x": "failed",
        "nope:on": "unknown id", ":on": "unknown id", "": "unknown id", "desk": "failed",
    }
    assert sent == [("10.0.0.5", "turn"), ("10.0.0.5", "brightness")]     # nothing else left the computer
    assert ran == ["Bed on", "Bed off", "Movie"]
    assert check_lights(lights.payload()) == []


def test_the_first_six_lights_are_kept_whatever_their_kind():
    configs = [LightConfig(f"l{n}", f"L{n}", "govee", ip=f"10.0.0.{n}") if n % 2 else
               LightConfig(f"l{n}", f"L{n}", "apple", shortcut="S") for n in range(8)]
    lights = Lights(configs, lambda name: None, sendto=lambda payload, addr: None)
    assert [c.id for c in lights.lights] == [f"l{n}" for n in range(MAX_LIGHTS)]
    assert [x["kind"] for x in lights.payload()["lights"]] == ["scene", "light"] * 3
    assert lights.handle("l6:run") == "unknown id" and lights.handle("l7:on") == "unknown id"   # left out
    assert lights.handle("l5:on") is None


# The board drops a light whose id is over 23 bytes of UTF-8 or has control characters.
OK_ID = "a" * 23
LONG_ID = "a" * 24
WIDE_ID = "é" * 12          # 12 characters, 24 bytes


def test_check_lights_flags_ids_the_board_drops():
    assert check_lights({"lights": [{"id": OK_ID}]}) == []
    for bad in (LONG_ID, WIDE_ID, "desk\nlamp"):
        assert check_lights({"lights": [{"id": bad}]}) == [
            "lights[0].id is one the board drops (over 23 bytes, or control characters)"]


def test_config_skips_lights_the_board_drops(tmp_path, caplog):
    from bureau import config

    cfg = tmp_path / "config.toml"
    cfg.write_text("".join(f'[[lights]]\nid = "{i}"\nname = "n{n}"\nkind = "shortcuts"\n'
                           for n, i in enumerate((OK_ID, LONG_ID, WIDE_ID), 1)), encoding="utf-8")
    c = config.load(cfg)
    assert [lc.id for lc in c.lights] == [OK_ID]
    assert len(c.skipped_lights) == 2
    assert "light 2 ('n2')" in c.skipped_lights[0] and "light 3 ('n3')" in c.skipped_lights[1]
    assert LONG_ID not in caplog.text and "light 2" in caplog.text
