"""Govee lights over Bluetooth: frames, replies (captured from a real H6102), and the Lights wiring
with a fake radio. No Bluetooth needed."""

import pytest

from bureau import config
from bureau.govee_setup import add_lights
from bureau.providers.base import ActionError
from bureau.providers.common import govee_ble as gb
from bureau.providers.common.lights import BLE_SEARCH_S, BLE_STALE_S, LightConfig, Lights, ble_scene_id
from bureau.tools.mock_board import check_lights

# What an H6102 (firmware 3.02.02) answered on 2026-11-28.
H6102_POWER_ON = bytes.fromhex("aa0101" + "00" * 16 + "aa")
H6102_BRIGHTNESS = bytes.fromhex("aa044d" + "00" * 16 + "e3")
H6102_SCENE = bytes.fromhex("aa05044429" + "00" * 14 + "c6")
H6102_RGBIC = bytes.fromhex("aa051501" + "00" * 15 + "bb")
H6102_ACK_MODE = bytes.fromhex("3305" + "00" * 17 + "36")


def test_frames_carry_the_xor_checksum():
    on = gb.power_frame(True)
    assert len(on) == 20 and on[:3] == b"\x33\x01\x01" and on[-1] == 0x33
    for captured in (H6102_POWER_ON, H6102_BRIGHTNESS, H6102_SCENE, H6102_RGBIC, H6102_ACK_MODE):
        assert gb.valid(captured)
    assert not gb.valid(H6102_BRIGHTNESS[:-1] + b"\x00") and not gb.valid(b"\xaa\x01")
    with pytest.raises(ValueError):
        gb.frame(0x33, 0x05, *range(18))


def test_profiles():
    assert gb.profile_for("H6102") == gb.Profile(gb.RGBIC, 255)    # checked on the strip: 200 is kept
    assert gb.profile_for("h6181") == gb.Profile(gb.RGBWW, 100)
    assert gb.profile_for("H6159") == gb.Profile(gb.LEGACY, 255)
    assert gb.profile_for("H6159", "rgbww") == gb.Profile(gb.RGBWW, 100)   # the dialect brings its scale
    assert gb.profile_for("H6076") == gb.Profile(gb.RGBIC, 100)
    assert gb.profile_for("") == gb.Profile(gb.LEGACY, 255)          # unknown: the classic strips
    assert gb.profile_for("H6181", "nonsense") == gb.Profile(gb.RGBWW, 100)
    assert gb.profile_for("H6181").scenes and not gb.profile_for("H6102").scenes
    assert gb.model_from_name("Govee_H6102_3456") == "H6102" and gb.model_from_name("GBK_H6181_9F1C") == "H6181"
    assert gb.model_from_name("ihoment_H6159_1A2B") == "H6159"
    for other in ("", "Govee", "GVH5075_1234", "Galaxy Buds", "Govee_Hxx_1", "Govee_H61025_1"):
        assert gb.model_from_name(other) == ""


def test_colour_white_brightness_and_scene_frames():
    ic, ww, legacy = gb.profile_for("H6102"), gb.profile_for("H6181"), gb.profile_for("H6159")
    # The RGBIC frame the H6102 took (mode reads back as 15 01 afterwards).
    assert gb.color_frame((255, 0, 0), ic)[:14] == bytes.fromhex("330515" "01ff0000" "0000000000" "ff7f")
    assert gb.color_frame((1, 2, 3), ww)[:6] == bytes.fromhex("33050d010203")
    assert gb.color_frame((1, 2, 3), legacy)[:7] == bytes.fromhex("33050201020300")
    w = gb.white_frame(2749, ww)                                     # 100 K steps on RGBWW
    assert w[:8] == bytes.fromhex("33050dffffff") + (2700).to_bytes(2, "big")
    assert gb.white_frame(4000, legacy)[3:7] == bytes.fromhex("ffffff01")
    assert gb.white_frame(6500, ic)[7:9] == (6500).to_bytes(2, "big")
    assert gb.brightness_frame(100, ic)[2] == 255 and gb.brightness_frame(1, ic)[2] == 3
    assert gb.brightness_frame(0, ww)[2] == 1 and gb.brightness_frame(150, ww)[2] == 100   # never 0, never > 100
    assert gb.scene_frame(0x2944)[:5] == bytes.fromhex("3305044429")
    warm, cool = gb.kelvin_to_rgb(2700), gb.kelvin_to_rgb(6500)
    assert warm[0] == 255 and warm[2] < 200 and cool[2] > 240


def test_status_from_real_replies():
    ic = gb.profile_for("H6102")
    st = gb.parse_status([H6102_POWER_ON, H6102_BRIGHTNESS, H6102_SCENE], ic)
    assert st == {"on": True, "brightness": 30, "mode": gb.SCENE_MODE}    # 0x4d of 255; a scene: no colour
    assert gb.parse_status([H6102_RGBIC], ic) == {"mode": gb.RGBIC}      # a colour it doesn't name
    ww = gb.profile_for("H6181")
    rgbww = gb.frame(0xAA, 0x05, 0x0D, 10, 20, 30, 0, 0)
    white = gb.frame(0xAA, 0x05, 0x0D, 0xFF, 0xFF, 0xFF, 0x0B, 0xB8)
    assert gb.parse_status([rgbww], ww)["color"] == (10, 20, 30)
    assert gb.parse_status([white], ww)["kelvin"] == 3000
    assert gb.parse_status([gb.frame(0xAA, 0x04, 150)], ww)["brightness"] == 100
    legacy = gb.profile_for("H6159")
    assert gb.parse_status([gb.frame(0xAA, 0x05, 0x02, 1, 2, 3, 0)], legacy)["color"] == (1, 2, 3)
    assert "color" not in gb.parse_status([gb.frame(0xAA, 0x05, 0x02, 255, 255, 255, 1)], legacy)
    broken = H6102_POWER_ON[:-1] + b"\x00"
    assert gb.parse_status([broken, gb.frame(0xAA, 0x01, 7), b"\xaa"], ic) == {}
    assert gb.acked([H6102_ACK_MODE], gb.color_frame((1, 2, 3), ic))
    assert not gb.acked([H6102_ACK_MODE], gb.power_frame(True))


class FakeLink:
    """Stands in for BleLink: acks every write (or not), answers queries with `status`."""

    def __init__(self):
        self.sent, self.ack, self.reachable, self.status = [], True, True, []

    def exchange(self, address, frames):
        self.sent.append((address, list(frames)))
        if not self.reachable:
            return None
        if frames and frames[0][0] == gb.READ:
            return list(self.status)
        return [gb.frame(gb.WRITE, f[1]) for f in frames] if self.ack else []

    def start(self):
        pass

    def stop(self):
        pass


def ble_lights(sku="H6102", **kw):
    link = FakeLink()
    lights = Lights([LightConfig("strip", "TV strip", "govee-ble", address="a4:c1:38:12:34:56", sku=sku, **kw)],
                    control_port=9, ble=link)
    return lights, link


def test_taps_are_confirmed_by_the_lights_acks():
    lights, link = ble_lights()
    item = lambda: lights.payload()["lights"][0]
    assert item()["link"] == "searching" and item()["can_color"] is True and "scenes" not in item()
    assert item()["via"] == "bluetooth"

    assert lights.handle("strip:rgb:ff7a00") is None
    address, frames = link.sent[-1]
    assert address == "A4:C1:38:12:34:56"
    assert frames == [gb.power_frame(True), gb.color_frame((255, 122, 0), gb.profile_for("H6102"))]  # off: on first
    assert item()["on"] is True and item()["color"] == "#FF7A00" and "link" not in item()

    assert lights.handle("strip:ct:2700") is None
    assert link.sent[-1][1] == [gb.white_frame(2700, gb.profile_for("H6102"))]   # already on: no power frame
    assert item()["kelvin"] == 2700 and "color" not in item()
    assert lights.handle("strip:bri:40") is None and item()["brightness"] == 40
    assert lights.handle("strip:off") is None and item()["on"] is False
    assert check_lights(lights.payload()) == []

    link.ack = False
    assert lights.handle("strip:on") == "failed" and item()["on"] is False   # not acknowledged: not shown as done
    link.reachable = False
    with pytest.raises(ActionError, match="not found"):
        lights.handle("strip:on")
    sent = len(link.sent)
    for bad in ("strip:rgb:GG0000", "strip:ct:1999", "strip:bri:²", "strip:run", "strip:dance"):
        assert lights.handle(bad) == "failed", bad
    with pytest.raises(ActionError, match="unknown id"):
        lights.handle("strip:scene:b0009")                # the H6102's scene codes aren't known here
    assert len(link.sent) == sent


def test_rgbww_scenes_and_status_reads(monkeypatch):
    lights, link = ble_lights(sku="H6181")
    item = lambda: lights.payload()["lights"][0]
    assert [s["name"] for s in item()["scenes"]][:2] == ["Sunrise", "Sunset"] and len(item()["scenes"]) == 8
    assert item()["scenes"][6] == {"id": ble_scene_id(0x09), "name": "Candlelight"}
    assert lights.handle("strip:scene:b0009") is None
    assert link.sent[-1][1][-1] == gb.scene_frame(0x09)

    link.status = [gb.frame(0xAA, 0x01, 1), gb.frame(0xAA, 0x04, 55), gb.frame(0xAA, 0x05, 0x0D, 0xFF, 0xFF, 0xFF, 0x0B, 0xB8)]
    lights.govee_ble.read(lights.lights[0])
    assert link.sent[-1][1] == list(gb.QUERIES)
    assert item()["on"] is True and item()["brightness"] == 55 and item()["kelvin"] == 3000

    # No answer: what it said goes stale, then the light reads as unreachable.
    link.reachable = False
    lights.govee_ble.read(lights.lights[0])
    assert item()["on"] is True
    import bureau.providers.common.lights as lights_mod
    now = lights_mod.time.monotonic()
    monkeypatch.setattr(lights_mod.time, "monotonic", lambda: now + BLE_STALE_S + 1)
    assert item()["on"] is None and item()["link"] == "unreachable"


def test_rgbic_keeps_the_colour_or_white_it_acknowledged():
    lights, link = ble_lights()
    assert lights.handle("strip:rgb:00ff00") is None
    link.status = [H6102_POWER_ON, H6102_BRIGHTNESS, H6102_RGBIC]   # "a colour or a white", not which
    lights.govee_ble.read(lights.lights[0])
    item = lights.payload()["lights"][0]
    assert item["color"] == "#00FF00" and item["brightness"] == 30
    assert lights.handle("strip:ct:3000") is None
    lights.govee_ble.read(lights.lights[0])                               # the H6102 reads back 15 01 00 00 again
    assert lights.payload()["lights"][0]["kelvin"] == 3000
    link.status = [H6102_POWER_ON, H6102_BRIGHTNESS, H6102_SCENE]   # someone picked a scene in the app
    lights.govee_ble.read(lights.lights[0])
    assert "color" not in lights.payload()["lights"][0]


def test_reconnects_start_one_poller_and_silent_lights_are_asked_less(monkeypatch):
    import bureau.providers.common.lights as lights_mod
    started = []
    monkeypatch.setattr(lights_mod.threading, "Thread", lambda target, daemon: type(
        "T", (), {"start": lambda self: started.append(target.__name__)})())
    lights, link = ble_lights()
    for _ in range(3):              # the companion calls start() on every connection to the board
        lights.start()
    assert started.count("_ble_poll") == 1

    link.reachable = False
    read = lambda: lights.govee_ble.read(lights.lights[0])          # -> how long it is left alone for now
    assert [read() for _ in range(7)] == [30, 60, 120, 120, 120, 120, 120]
    link.reachable = True
    assert lights.handle("strip:on") is None                       # a tap that gets through...
    link.reachable = False
    assert read() == 30                                            # ...ends the backoff too: it starts over
    link.reachable, link.status = True, [H6102_POWER_ON, H6102_BRIGHTNESS]
    assert read() == 0 and lights.payload()["lights"][0]["on"] is True
    link.reachable = False
    assert read() == 30                                            # and an answer ends it as well


def test_a_slow_status_read_does_not_undo_a_newer_tap():
    lights, link = ble_lights()
    real = link.exchange

    def exchange(address, frames):
        if frames[0][0] == gb.READ:            # while the read is out, the board's tap lands
            link.exchange = real
            assert lights.handle("strip:rgb:0000ff") is None
            return [gb.frame(0xAA, 0x01, 0), H6102_BRIGHTNESS]
        return real(address, frames)

    link.exchange = exchange
    lights.govee_ble.read(lights.lights[0])
    item = lights.payload()["lights"][0]
    assert item["on"] is True and item["color"] == "#0000FF"


def test_a_read_after_a_tap_counts_even_when_the_clock_has_not_moved(monkeypatch):
    # time.monotonic() can stand still for ~16 ms on Windows: a tap and the next read then carry
    # the same time, and the read (which started after the tap) must still be taken.
    import bureau.providers.common.lights as lights_mod
    now = lights_mod.time.monotonic()
    monkeypatch.setattr(lights_mod.time, "monotonic", lambda: now)
    lights, link = ble_lights()
    assert lights.handle("strip:rgb:00ff00") is None
    link.status = [gb.frame(0xAA, 0x01, 0), H6102_BRIGHTNESS]
    lights.govee_ble.read(lights.lights[0])
    assert lights.payload()["lights"][0]["on"] is False


def test_unreachable_after_the_search_window(monkeypatch):
    lights, _ = ble_lights()
    import bureau.providers.common.lights as lights_mod
    now = lights_mod.time.monotonic()
    monkeypatch.setattr(lights_mod.time, "monotonic", lambda: now + BLE_SEARCH_S + 1)
    assert lights.payload()["lights"][0]["link"] == "unreachable"


def test_missing_bluetooth_extra(monkeypatch):
    monkeypatch.setattr(gb, "bluetooth_available", lambda: False)
    lights = Lights([LightConfig("strip", "Strip", "govee-ble", address="A4:C1:38:12:34:56")], control_port=9)
    lights.start()
    with pytest.raises(ActionError, match="missing dependency"):
        lights.handle("strip:on")
    lights.stop()
    assert Lights([LightConfig("x", "X", "govee-ble")], control_port=9).lights == []   # no address: ignored


def test_scan_adds_bluetooth_lights_but_not_lan_ones(tmp_path):
    path = tmp_path / "config.toml"
    path.write_text('[[lights]]\nid = "desk"\nkind = "govee"\ndevice = "1F:80:A4:C1:38:AB:CD:EF"\n', encoding="utf-8")
    found = [{"address": "A4:C1:38:AB:CD:EF", "name": "Govee_H6046_CDEF", "model": "H6046", "rssi": -35},
             {"address": "A4:C1:38:12:34:56", "name": "Govee_H6102_3456", "model": "H6102", "rssi": -43}]
    said = []
    assert add_lights(found, path, ask=lambda q: "TV strip", out=said.append) == 1
    assert any("already set up as 'desk' over the LAN" in s for s in said)
    strip = config.load(path).lights[-1]
    assert (strip.id, strip.kind, strip.address, strip.sku) == ("tv-strip", "govee-ble", "A4:C1:38:12:34:56", "H6102")
    said.clear()
    assert add_lights(found[1:], path, ask=lambda q: "again", out=said.append) == 0
    assert any("already set up as 'tv-strip'" in s for s in said)
