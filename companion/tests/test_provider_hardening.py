"""Hardening of the provider modules against odd input from the network and the disk."""

import json
import os
import stat
import time

import pytest

from bureau.providers.common import govee_ble, net, transit_app, transit_stm
from bureau.providers.common.files import write_private
from bureau.providers.common.lights import LightConfig, Lights, govee_message, parse_govee_scan
from bureau.providers.common.transit_app import AppStop, TransitApp, TransitAppConfig, parse_departures


def _reply(*times):
    items = [{"departure_time": t} for t in times]
    return {"route_departures": [{"global_stop_id": "STM:1", "route_short_name": "24",
                                  "merged_itineraries": [{"schedule_items": items}]}]}


def test_transit_drops_non_finite_departure_times():
    rows = parse_departures(_reply(float("inf"), float("nan"), 2000), [AppStop("STM:1")], 1000)
    assert rows[0]["times"] == [2000.0]


def test_transit_drops_non_finite_times_from_saved_state(tmp_path):
    state = tmp_path / "transit-state.json"
    state.write_text('{"month": "2026-12", "calls": 3, "last_call": Infinity, "fetched_at": NaN,'
                     ' "rows": [{"route": "24", "label": "x", "times": [Infinity, NaN, 2000]}], "lines": []}')
    t = TransitApp(TransitAppConfig(api_key="k", stops=[AppStop("STM:1")], state=state), clock=lambda: 1000.0)
    assert t._rows[0]["times"] == [2000]
    assert t._last_call == 0.0 and t._fetched_at == 0.0


def test_html_strip_is_linear_on_many_unclosed_tags():
    evil = "<" * 200_000
    start = time.monotonic()
    transit_app._clean(evil)
    transit_stm._text([{"language": "en", "text": evil}], "en")
    assert time.monotonic() - start < 1.0
    assert transit_app._clean("a <b>bold</b> c") == "a bold c"


def test_govee_lan_ignores_answers_from_outside_the_home_networks():
    lan = Lights([LightConfig("desk", "Desk", "govee", device="AA:BB")], sendto=lambda payload, addr: None).govee
    lan.received(govee_message("scan", {"device": "AA:BB"}), "203.0.113.9")
    lan.received(govee_message("scan", {"device": "AA:BB"}), "100.64.0.5")
    assert "desk" not in lan._ip
    lan.received(govee_message("scan", {"device": "AA:BB"}), "192.168.1.20")
    assert lan._ip["desk"] == "192.168.1.20"


def test_scan_answers_keep_printable_text_only():
    raw = govee_message("scan", {"device": "AA:BB", "sku": "H6\x1b[2J008\n"})
    assert parse_govee_scan(raw) == {"device": "AA:BB", "model": "H6[2J008"}
    assert parse_govee_scan(govee_message("scan", {"device": "AA:BB\x1b"})) is None
    assert parse_govee_scan(govee_message("scan", {"device": "ZZ:QQ"})) is None
    assert govee_ble.printable("ihoment_H6008_\x07ABCD\u202e") == "ihoment_H6008_ABCD"


def test_write_private_is_atomic_and_owner_only(tmp_path):
    path = tmp_path / "state.json"
    write_private(path, '{"a": 1}')
    write_private(path, '{"a": 2}')
    assert json.loads(path.read_text(encoding="utf-8")) == {"a": 2}
    assert not (tmp_path / "state.json.tmp").exists()
    if os.name != "nt":
        assert stat.S_IMODE(path.stat().st_mode) == 0o600


def test_webcal_links_are_fetched_over_https(monkeypatch):
    seen = []

    class Resp:
        def __enter__(self):
            return self

        def __exit__(self, *a):
            return False

        def read(self, n):
            return b"BEGIN:VCALENDAR"

    monkeypatch.setattr(net.urllib.request, "urlopen", lambda req, timeout: seen.append(req.full_url) or Resp())
    assert net.http_get("webcal://example.com/cal.ics") == b"BEGIN:VCALENDAR"
    assert seen == ["https://example.com/cal.ics"]
    with pytest.raises(ValueError):
        net.http_get("file:///etc/passwd")
