"""Transit app source: hours, the call budget, parsing and countdown (no network)."""

import datetime
import json

import pytest

from bureau import config
from bureau.providers.common.transit_app import (AppStop, TransitApp, TransitAppConfig, countdown, find_stops,
                                                 in_window, interval, parse_departures, parse_lines,
                                                 parse_window, window_seconds_left)

COMMUTE = [parse_window("mon-fri 06:30-09:30"), parse_window("mon-fri 15:30-18:30")]


def local(y, mo, d, h=0, mi=0):
    return datetime.datetime(y, mo, d, h, mi)


def ts(dt):
    return dt.timestamp()


# ---- hours ------------------------------------------------------------------------------

def test_parse_window_forms():
    w = parse_window("mon-fri 06:30-09:30")
    assert w.days == frozenset(range(5)) and (w.start, w.end) == (390, 570)
    assert parse_window("07:00-19:00").days == frozenset(range(7))
    assert parse_window("sat,sun 10:00-14:00").days == frozenset({5, 6})
    assert parse_window("fri-mon 08:00-09:00").days == frozenset({4, 5, 6, 0})
    assert parse_window("00:00-24:00").end == 1440


@pytest.mark.parametrize("bad", ["", "mon-fri", "funday 06:00-07:00", "09:00-08:00", "mon 25:00-26:00"])
def test_parse_window_rejects(bad):
    with pytest.raises(ValueError):
        parse_window(bad)


def test_in_window():
    monday_7 = local(2026, 11, 30, 7, 0)            # 2026-11-30 is a Monday
    assert in_window(COMMUTE, monday_7)
    assert not in_window(COMMUTE, local(2026, 11, 30, 12, 0))
    assert not in_window(COMMUTE, local(2026, 11, 28, 7, 0))        # Saturday
    assert not in_window(COMMUTE, local(2026, 11, 30, 9, 30))       # the end is not inside
    assert in_window([], local(2026, 11, 28, 3, 0))                 # no hours = always


def test_window_seconds_left_to_month_end():
    # From Monday 2026-11-30 00:00: one weekday left in November, two 3 h windows.
    assert window_seconds_left(COMMUTE, local(2026, 11, 30)) == 6 * 3600
    # Halfway through the morning window: 1.5 h + 3 h.
    assert window_seconds_left(COMMUTE, local(2026, 11, 30, 8, 0)) == 4.5 * 3600
    # All day: the seconds to midnight of the 1st.
    assert window_seconds_left([], local(2026, 11, 30, 23, 0)) == 3600


def test_interval_spreads_the_budget_and_has_a_floor():
    cfg = TransitAppConfig(windows=COMMUTE, monthly_calls=1500, reserve=50, min_interval_s=180)
    start = local(2026, 12, 1)                       # December: 23 weekdays, 6 h each
    every = interval(cfg, 0, start)
    assert every == pytest.approx(23 * 6 * 3600 / 1450)
    assert every > 180                               # ~5.7 min with this budget
    # Late in the month with calls to spare: the floor holds.
    assert interval(cfg, 0, local(2026, 12, 31, 18, 0)) == 180
    # Budget spent (the reserve is kept): no more calls.
    assert interval(cfg, 1450, start) is None


# ---- parsing ----------------------------------------------------------------------------

NOW = 1_800_000_000.0


def route(stop, name, times, route_type=3, alerts=None, stop_name="Sherbrooke / Saint-Denis", cancelled=()):
    items = [{"departure_time": NOW + m * 60, "is_real_time": True, "is_cancelled": m in cancelled}
             for m in times]
    return {"global_stop_id": stop, "route_short_name": name, "route_type": route_type,
            "alerts": alerts or [],
            "merged_itineraries": [{"closest_stop": {"stop_name": stop_name}, "schedule_items": items}]}


def test_parse_departures_rows_per_stop_and_route():
    data = {"route_departures": [
        route("STM:1", "24", [12, 3, 25, 40], cancelled=(25,)),
        route("STM:1", "30", [7]),
        route("STM:2", "55", [1]),
        route("STM:9", "99", [1]),                                   # not asked for
    ]}
    stops = [AppStop("STM:1", route="24", label="Sherbrooke O"), AppStop("STM:2")]
    rows = parse_departures(data, stops, NOW)
    assert [(r["route"], r["label"]) for r in rows] == [("24", "Sherbrooke O"), ("55", "Sherbrooke / Saint-Denis")]
    assert rows[0]["times"] == [NOW + 180, NOW + 720, NOW + 2400]    # sorted, cancelled one gone
    # A stop without a route lists every route there.
    every = parse_departures(data, [AppStop("STM:1")], NOW)
    assert [r["route"] for r in every] == ["24", "30"]


def test_parse_departures_survives_junk():
    assert parse_departures(None, [AppStop("STM:1")], NOW) == []
    assert parse_departures({"route_departures": [None, {"global_stop_id": "STM:1"}, "x"]},
                            [AppStop("STM:1", route="24")], NOW) == [{"route": "24", "label": "STM:1", "times": []}]


def test_parse_departures_caps_rows():
    data = {"route_departures": [route("STM:1", str(n), [5]) for n in range(10)]}
    assert len(parse_departures(data, [AppStop("STM:1")], NOW)) == 6


def test_parse_lines_from_metro_routes():
    alert = {"title": "<b>Service disruption</b> between Berri-UQAM and Lionel-Groulx",
             "active_periods": [{"start": NOW - 60, "end": None}]}
    old = {"title": "Was a problem", "active_periods": [{"start": NOW - 7200, "end": NOW - 3600}]}
    data = {"route_departures": [
        route("STM:M1", "1", [2], route_type=1, alerts=[old]),
        route("STM:M2", "2", [2], route_type=1, alerts=[alert]),
        route("STM:M2", "2", [5], route_type=1),                     # other direction, no alert
        route("STM:B", "24", [2], route_type=3, alerts=[alert]),     # a bus, not a line
    ]}
    assert parse_lines(data, NOW) == [
        {"id": "1", "status": "normal"},
        {"id": "2", "status": "alert", "text": "Service disruption between Berri-UQAM and Lionel-Groulx"},
    ]


def test_countdown_and_running_out():
    rows = [{"route": "24", "label": "A", "times": [NOW + 30, NOW + 600, NOW + 1200, NOW + 1800]},
            {"route": "55", "label": "B", "times": [NOW - 60]}]
    fresh = countdown(rows, NOW, age=60)
    assert fresh == [{"route": "24", "label": "A", "minutes": [0, 10, 20]},
                     {"route": "55", "label": "B", "minutes": []}]      # fresh: truly nothing coming
    later = countdown(rows, NOW + 900, age=900)
    assert later == [{"route": "24", "label": "A", "minutes": [5, 15]}]  # old: the empty row is unknown


# ---- the source: budget, hours and the saved state ------------------------------------

class FakeApi:
    def __init__(self, reply=None, fail=False):
        self.reply = reply if reply is not None else {"route_departures": [route("STM:1", "24", [4, 9])]}
        self.fail, self.urls, self.headers = fail, [], []

    def __call__(self, url, headers):
        self.urls.append(url)
        self.headers.append(headers)
        if self.fail:
            raise OSError("HTTP 429")
        return json.dumps(self.reply).encode()


def make(tmp_path, clock, api, **kw):
    cfg = TransitAppConfig(api_key="k", stops=[AppStop("STM:1", route="24", label="A")],
                           windows=COMMUTE, state=tmp_path / "state.json", **kw)
    return TransitApp(cfg, clock=lambda: clock[0], fetch=api)


def test_calls_only_in_hours_and_counts_down_between(tmp_path):
    api = FakeApi()
    clock = [ts(local(2026, 11, 30, 12, 0))]            # Monday noon: outside the hours
    src = make(tmp_path, clock, api)
    assert src.read() == {} and api.urls == []

    clock[0] = ts(local(2026, 11, 30, 7, 0)) - (NOW - NOW)   # 07:00: inside, first call
    api.reply = {"route_departures": [{"global_stop_id": "STM:1", "route_short_name": "24", "merged_itineraries": [
        {"schedule_items": [{"departure_time": clock[0] + 240}, {"departure_time": clock[0] + 540}]}]}]}
    assert src.read() == {"departures": [{"route": "24", "label": "A", "minutes": [4, 9]}]}
    assert len(api.urls) == 1
    url = api.urls[0]
    assert "stop_departures" in url and "global_stop_ids=STM%3A1" in url and "k" not in url.split("?")[1]
    assert api.headers[0]["apiKey"] == "k"

    clock[0] += 120                                      # two minutes on: no call, counted down
    assert src.read() == {"departures": [{"route": "24", "label": "A", "minutes": [2, 7]}]}
    assert len(api.urls) == 1


def test_budget_survives_a_restart(tmp_path):
    api = FakeApi()
    clock = [ts(local(2026, 11, 30, 7, 0))]
    make(tmp_path, clock, api).read()
    assert len(api.urls) == 1
    again = make(tmp_path, clock, api)                   # restarted a minute later
    clock[0] += 60
    again.read()
    assert len(api.urls) == 1                            # the last call is remembered
    assert again.calls_this_month == 1
    clock[0] = ts(local(2026, 12, 1, 7, 0))              # a new month starts the count again
    assert again.calls_this_month == 0
    again.read()
    assert again.calls_this_month == 1


def test_spent_budget_stops_calling(tmp_path):
    api = FakeApi()
    clock = [ts(local(2026, 11, 30, 7, 0))]
    (tmp_path / "state.json").write_text(json.dumps({"month": "2026-11", "calls": 1450}))
    src = make(tmp_path, clock, api)
    assert src.read() == {} and api.urls == []


def test_failure_counts_and_backs_off(tmp_path):
    api = FakeApi(fail=True)
    clock = [ts(local(2026, 11, 30, 7, 0))]
    src = make(tmp_path, clock, api)
    assert src.read() == {}
    clock[0] += 200
    src.read()
    assert len(api.urls) == 1                            # backing off (60 s doubling, monotonic)
    assert src.calls_this_month == 1


def test_capabilities_need_key_and_stops(tmp_path):
    assert TransitApp(TransitAppConfig(api_key="k")).capabilities == set()
    assert TransitApp(TransitAppConfig(stops=[AppStop("STM:1")])).capabilities == set()
    assert TransitApp(TransitAppConfig(api_key="k", stops=[AppStop("STM:1")])).capabilities == {"transit"}


def test_find_stops_two_calls(tmp_path):
    replies = iter([
        {"stops": [{"global_stop_id": "STM:1", "stop_name": "Sherbrooke", "stop_code": "52552", "distance": 80},
                   {"global_stop_id": "STM:2", "stop_name": "Berri-UQAM", "distance": 300}]},
        {"route_departures": [{"global_stop_id": "STM:1", "route_short_name": "24"},
                              {"global_stop_id": "STM:2", "route_short_name": "1"},
                              {"global_stop_id": "STM:2", "route_short_name": "2"}]},
    ])
    src = TransitApp(TransitAppConfig(api_key="k", state=tmp_path / "s.json"),
                     fetch=lambda url, h: json.dumps(next(replies)).encode())
    found = find_stops(src, 45.5, -73.5)
    assert found == [{"id": "STM:1", "name": "Sherbrooke", "code": "52552", "metres": 80, "routes": ["24"]},
                     {"id": "STM:2", "name": "Berri-UQAM", "code": "", "metres": 300, "routes": ["1", "2"]}]
    assert src.calls_this_month == 2


# ---- config -----------------------------------------------------------------------------

def test_config_section(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_TRANSIT_KEY", "secret-key")
    path = tmp_path / "config.toml"
    path.write_text('''
[transit_app]
hours = ["mon-fri 06:30-09:30", "mon-fri 15:30-18:30"]
monthly_calls = 1500

[[transit_app.stops]]
stop = "STM:52552"
route = "24"
label = "Sherbrooke O"
''', encoding="utf-8")
    cfg = config.load(path)
    ta = cfg.transit_app
    assert ta.api_key == "secret-key" and ta.windows == COMMUTE
    assert ta.stops == [AppStop("STM:52552", "24", "Sherbrooke O")]
    assert ta.state == tmp_path / "transit-app-state.json"
    assert "secret-key" in config.secrets(cfg)
    assert config.secret_sources(cfg)["Transit key"] == ("secret-key", "$BUREAU_TRANSIT_KEY")


def test_config_bad_hours(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_TRANSIT_KEY", "k")
    path = tmp_path / "config.toml"
    path.write_text('[transit_app]\nhours = ["weekdays 7-9"]\n', encoding="utf-8")
    with pytest.raises(config.ConfigError, match="transit hours"):
        config.load(path)


def test_companion_picks_transit_app(tmp_path, monkeypatch):
    from bureau.app import Companion
    from bureau.providers import load as load_providers
    from bureau.providers.common.transit_app import TransitApp as Source

    cfg = config.Config()
    cfg.transit_app = TransitAppConfig(api_key="k", stops=[AppStop("STM:1")], state=tmp_path / "s.json")
    assert isinstance(Companion(cfg, load_providers()).transit, Source)
