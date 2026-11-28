"""STM parsing, fed with samples shaped like the real responses (no network)."""

import pytest

from bureau import config
from bureau.app import Companion
from bureau.providers import load as load_providers
from bureau.providers.common.transit_stm import (Stop, StmTransit, TransitConfig,
                                                 parse_departures, parse_status)


def alert(line, en, fr=None, entities=None):
    return {
        "informed_entities": entities if entities is not None else [{"route_short_name": line}],
        "description_texts": [{"language": "fr", "text": fr or en}, {"language": "en", "text": en}],
    }


def test_status_normal_alert_and_unknown():
    data = {"alerts": [
        alert("1", "Normal métro service", "Service normal du métro"),
        alert("2", "<p>Service disruption between Berri-UQAM and Côte-Vertu.</p>",
              "Interruption de service entre Berri-UQAM et Côte-Vertu."),
        alert("2", "A second, later message"),
        alert("5", "Normal métro service"),
        alert("24", "Bus 24 detour"),                                    # a bus route, not a metro line
        alert("4", "Elevator out of service",                            # about a stop, not the line
              entities=[{"route_short_name": "4"}, {"stop_code": "10118"}]),
    ]}
    assert parse_status(data, "en") == [
        {"id": "1", "status": "normal"},
        {"id": "2", "status": "alert", "text": "Service disruption between Berri-UQAM and Côte-Vertu."},
        {"id": "4", "status": "unknown"},
        {"id": "5", "status": "normal"},
    ]
    assert parse_status(data, "fr")[1]["text"].startswith("Interruption de service")
    assert parse_status(data, "fr")[0] == {"id": "1", "status": "normal"}


def test_status_alert_wins_over_normal_and_long_text_is_cut():
    data = {"alerts": [alert("1", "Normal métro service"), alert("1", "x" * 300)]}
    line = parse_status(data)[0]
    assert line["status"] == "alert" and len(line["text"]) == 120 and line["text"].endswith("…")


@pytest.mark.parametrize("junk", [None, [], {}, {"alerts": None}, {"alerts": ["x", {}]}])
def test_status_survives_junk(junk):
    assert [line["status"] for line in parse_status(junk)] == ["unknown"] * 4


def make_feed(trips):
    pb2 = pytest.importorskip("google.transit.gtfs_realtime_pb2")
    feed = pb2.FeedMessage()
    feed.header.gtfs_realtime_version = "2.0"
    for i, (route, stops) in enumerate(trips):
        e = feed.entity.add()
        e.id = str(i)
        e.trip_update.trip.trip_id = f"t{i}"
        e.trip_update.trip.route_id = route
        for stop_id, when, use_arrival in stops:
            stu = e.trip_update.stop_time_update.add()
            stu.stop_id = stop_id
            (stu.arrival if use_arrival else stu.departure).time = when
    return feed


def test_departures():
    now = 1_800_000_000
    feed = make_feed([
        ("24", [("52552", now + 200, False), ("99999", now + 260, False)]),
        ("24", [("52552", now + 12 * 60 + 5, True)]),        # only an arrival time
        ("24", [("52552", now + 25 * 60, False)]),
        ("24", [("52552", now + 40 * 60, False)]),           # 4th: more than fits
        ("24", [("52552", now - 90, False)]),                # already gone
        ("105", [("52552", now + 7 * 60, False)]),           # another bus at the same stop
        ("80", [("51234", now + 59, False)]),
    ])
    stops = [Stop("52552", "24", "Sherbrooke O"), Stop("51234", label="Parc"), Stop("50000", "55", "Nowhere")]
    assert parse_departures(feed, stops, now) == [
        {"route": "24", "label": "Sherbrooke O", "minutes": [3, 12, 25]},
        {"route": "80", "label": "Parc", "minutes": [0]},
        {"route": "55", "label": "Nowhere", "minutes": []},
    ]
    # No route given: one row per bus seen at the stop.
    assert [r["route"] for r in parse_departures(feed, [Stop("52552")], now)] == ["105", "24"]


def test_capability_needs_a_key():
    assert StmTransit(TransitConfig()).capabilities == set()
    assert StmTransit(TransitConfig(api_key="k")).capabilities == {"transit"}
    assert StmTransit(TransitConfig(api_key="k", metro=False)).capabilities == set()


def test_read_uses_both_feeds_and_caches_status(monkeypatch):
    now = 1_800_000_000
    feed = make_feed([("24", [("52552", now + 300, False)])])
    calls = []

    def fake_get(self, url):
        calls.append(url)
        if "etatservice" in url:
            return b'{"alerts": [{"informed_entities": [{"route_short_name": "1"}], ' \
                   b'"description_texts": [{"language": "en", "text": "Normal metro service"}]}]}'
        return feed.SerializeToString()

    monkeypatch.setattr(StmTransit, "_get", fake_get)
    monkeypatch.setattr("time.time", lambda: now)
    t = StmTransit(TransitConfig(api_key="k", stops=[Stop("52552", "24", "Home")]))
    first = t.read()
    assert first["lines"][0] == {"id": "1", "status": "normal"}
    assert first["departures"] == [{"route": "24", "label": "Home", "minutes": [5]}]
    t.read()
    assert sum("etatservice" in u for u in calls) == 1   # status is cached for 5 minutes
    assert sum("tripUpdates" in u for u in calls) == 2


def test_read_leaves_out_what_failed(monkeypatch):
    def boom(self, url):
        raise OSError("no network")

    monkeypatch.setattr(StmTransit, "_get", boom)
    assert StmTransit(TransitConfig(api_key="k")).read() == {}


def test_config_section(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_STM_KEY", "secret")
    monkeypatch.setenv("BUREAU_TOKEN", "t")
    path = tmp_path / "config.toml"
    path.write_text('[display]\nlang = "fr"\n[transit]\n[[transit.stops]]\nstop = 52552\nroute = 24\n',
                    encoding="utf-8")
    cfg = config.load(path)
    # An old [display] lang = "fr" is ignored: alerts are always in English (French as fallback).
    assert cfg.transit.api_key == "secret" and cfg.transit.lang == "en" and cfg.transit.metro
    assert cfg.transit.stops == [Stop("52552", "24", "")]
    assert "transit" in Companion(cfg, load_providers()).capabilities

    path.write_text("", encoding="utf-8")   # no [transit] section: off, key not even read
    assert config.load(path).transit.api_key == ""
