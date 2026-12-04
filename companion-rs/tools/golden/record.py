"""Records what the Python companion produces, for the Rust parity tests (companion-rs/tests/golden).

Run from companion/:   uv run --extra art python ../companion-rs/tools/golden/record.py [group ...]
Python is frozen, so this runs once per ported feed; the Rust tests never run it. Deleted with
companion/ in M4.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

OUT = Path(__file__).resolve().parents[2] / "tests" / "golden"


def write(name: str, data) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / name).write_text(json.dumps(data, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    print("wrote", name)


def record_stats() -> None:
    from bureau.providers.common import stats as S

    # cpu %, memory [total, available], disk [used, total], net [[sent, recv] before, [sent, recv] after, seconds]
    inputs = [
        {"cpu": 23.449, "mem": [34359738368, 19327352832], "disk": [442700000000, 1024209543168],
         "net": [[1000000, 5000000], [1150000, 5290000], 1.0]},
        {"cpu": 0.25, "mem": [8589934592, 8589934591], "disk": [0, 500000000000],
         "net": [[10, 10], [5, 5], 1.0]},                                   # counters went back: unknown
        {"cpu": 100.0, "mem": [17179869184, 0], "disk": [999999999999, 1000000000000],
         "net": [[0, 0], [125000, 250000], 2.0]},
        {"cpu": 0.35, "mem": [4294967296, 1048576], "disk": [536870912, 1073741824],
         "net": [[0, 0], [1, 1], 0.0]},                                     # no time passed: the 1 ms floor
        {"cpu": 12.05, "mem": [1073741824, 1073741823], "disk": [1610612736, 3221225472],
         "net": [[7, 9], [7, 9], 5.0]},
    ]
    cases = []
    for c in inputs:
        before, after, dt = c["net"]
        nets = [SimpleNamespace(bytes_sent=before[0], bytes_recv=before[1]),
                SimpleNamespace(bytes_sent=after[0], bytes_recv=after[1])]
        fake = SimpleNamespace(
            cpu_percent=mock.Mock(side_effect=[0.0, c["cpu"]]),
            virtual_memory=lambda c=c: SimpleNamespace(total=c["mem"][0], available=c["mem"][1]),
            disk_usage=lambda _p, c=c: SimpleNamespace(used=c["disk"][0], total=c["disk"][1], free=c["disk"][1] - c["disk"][0]),
            net_io_counters=mock.Mock(side_effect=nets),
        )
        with mock.patch.object(S, "psutil", fake), mock.patch.object(S.time, "monotonic", side_effect=[0.0, dt]):
            provider = S.PsutilStats()
            cases.append({"input": c, "expected": provider.read()})
    write("stats.json", cases)


def record_art() -> None:
    import hashlib
    import io
    import random

    from PIL import Image, ImageDraw
    from bureau import art

    covers = OUT / "art" / "covers"
    covers.mkdir(parents=True, exist_ok=True)

    def gradient(w, h, c0, c1):
        img = Image.new("RGB", (w, h))
        px = img.load()
        for x in range(w):
            t = x / (w - 1)
            col = tuple(round(c0[i] + (c1[i] - c0[i]) * t) for i in range(3))
            for y in range(h):
                px[x, y] = col
        return img

    red = gradient(640, 640, (200, 20, 30), (90, 10, 20))
    ImageDraw.Draw(red).ellipse((200, 200, 440, 440), fill=(20, 40, 200))
    red.save(covers / "red.png")
    gradient(500, 300, (10, 20, 120), (5, 10, 60)).save(covers / "deepblue.png")      # not square: cropped
    gradient(400, 400, (40, 40, 40), (200, 200, 200)).save(covers / "grey.png")       # no accent
    alpha = Image.new("RGBA", (300, 300), (30, 180, 80, 255))
    ImageDraw.Draw(alpha).ellipse((0, 0, 150, 150), fill=(0, 0, 0, 0))
    alpha.save(covers / "alpha.png")                                                    # alpha is dropped
    tiny = Image.new("RGB", (40, 40))
    d = ImageDraw.Draw(tiny)
    for i in range(0, 40, 4):
        d.rectangle((i, 0, i + 1, 39), fill=(250, 200 - i * 4, 20 + i * 5))
    tiny.save(covers / "tiny.png")                                                      # upscaled
    bars = Image.new("RGB", (640, 640))
    d = ImageDraw.Draw(bars)
    for i, col in enumerate([(220, 40, 40), (240, 180, 30), (40, 190, 90), (40, 120, 220), (150, 60, 200)]):
        d.rectangle((i * 128, 0, i * 128 + 127, 639), fill=col)
    bars.save(covers / "bars.jpg", quality=90)                                          # JPEG: tolerance

    expected = []
    for path in sorted(covers.iterdir()):
        data = path.read_bytes()
        entry = {"file": path.name, "sha256": {}, "accent": art.accent(data)}
        for size in (64, 200, 352):
            frame, accent = art.process(data, size)
            assert accent == entry["accent"] or size != 200, (path.name, size)   # art.accent() works at 200
            entry["sha256"][str(size)] = hashlib.sha256(frame).hexdigest()
            if (path.suffix == ".png" and size == 64) or (path.suffix == ".jpg" and size == 352):
                (OUT / "art" / f"{path.name}.{size}.bin").write_bytes(frame)
                entry["frame"] = f"{path.name}.{size}.bin"
            if path.suffix == ".jpg" and size == 200:   # the other size the JPEG tolerance test checks
                (OUT / "art" / f"{path.name}.{size}.bin").write_bytes(frame)
                entry["frame_200"] = f"{path.name}.{size}.bin"
        expected.append(entry)
    write("art/expected.json", expected)

    rng = random.Random(7)
    pack = []
    for n in (1, 2, 3, 4):
        rgb = bytes(rng.randrange(256) for _ in range(n * n * 3))
        pack.append({"size": n, "rgb": rgb.hex(), "frame": art._rgb565(Image.frombytes("RGB", (n, n), rgb), n).hex()})
    extremes = bytes([0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 255, 0])
    pack.append({"size": 2, "rgb": extremes.hex(), "frame": art._rgb565(Image.frombytes("RGB", (2, 2), extremes), 2).hex()})
    write("pack.json", pack)

    def px(*colours, noise=0):
        out = [c for c, n in colours for _ in range(n)]
        out += [(rng.randrange(256), rng.randrange(256), rng.randrange(256)) for _ in range(noise)]
        return out

    sets = {
        "empty": [],
        "vivid_red_on_grey": px(((220, 30, 40), 150), ((128, 128, 128), 250)),
        "deep_blue_needs_lightening": px(((10, 20, 160), 300), ((20, 20, 20), 100)),
        "all_grey": px(((128, 128, 128), 400)),
        "specks_under_3_percent": px(((250, 20, 20), 8), ((128, 128, 128), 392)),
        "two_hues_green_wins": px(((30, 200, 60), 200), ((220, 30, 40), 120), ((90, 90, 90), 80)),
        "noise": px(noise=400),
        "pale": px(((250, 235, 235), 400)),
    }
    write("accent_pixels.json", [
        {"name": k, "pixels": b"".join(bytes(p) for p in v).hex(),
         "accent": (art.hex_colour(art.pick_accent(v)) if art.pick_accent(v) else None)}
        for k, v in sets.items()
    ])

def record_media() -> None:
    from bureau.providers.base import NowPlaying

    inputs = [
        {"playing": True, "title": "S", "artist": "A", "position_s": 3, "duration_s": 200,
         "can_seek": True, "can_volume": True, "volume": 62},
        {"playing": True, "title": "S", "can_seek": True},                                  # no duration: no seek
        {"playing": True, "title": "S", "duration_s": 100, "can_seek": False},
        {"playing": False, "can_volume": True, "volume": 130},                               # clamped, no track
        {"playing": False, "volume": 50},                                                    # can't set: not sent
        {"playing": False},
        {"playing": False, "title": "Paused", "artist": "B", "app": "Spotify", "position_s": 0, "duration_s": 243},
        {"playing": True, "title": "Midnight City", "artist": "M83", "app": "Chrome", "album": "Hurry Up",
         "position_s": 73, "duration_s": 243, "can_seek": True},
        {"playing": True, "title": "Live", "duration_s": 0, "can_seek": True},
        {"playing": False, "can_volume": True, "volume": 0},
    ]
    write("media.json", [{"input": i, "expected": NowPlaying(**i).to_payload()} for i in inputs])


def record_transit() -> None:
    """The Transit app source: parsing, countdown, hours, and the HTML stripping alerts go through."""
    import datetime

    from bureau.providers.common import net, transit_app as A
    from bureau.providers.common.transit_app import AppStop

    now = 1_800_000_000.0

    def route(stop, name, minutes, route_type=3, alerts=None, stop_name="Sherbrooke / Saint-Denis", cancelled=()):
        items = [{"departure_time": now + m * 60, "is_real_time": True, "is_cancelled": m in cancelled}
                 for m in minutes]
        return {"global_stop_id": stop, "route_short_name": name, "route_type": route_type,
                "alerts": alerts or [],
                "merged_itineraries": [{"closest_stop": {"stop_name": stop_name}, "schedule_items": items}]}

    alert = {"title": "<b>Service disruption</b> between Berri-UQAM &amp; Lionel-Groulx",
             "active_periods": [{"start": now - 60, "end": None}]}
    old = {"title": "Was a problem", "active_periods": [{"start": now - 7200, "end": now - 3600}]}
    replies = [
        {"route_departures": [route("STM:1", "24", [12, 3, 25, 40], cancelled=(25,)), route("STM:1", "30", [7]),
                              route("STM:2", "55", [1]), route("STM:9", "99", [1]),
                              route("STM:M1", "1", [2], 1, [old]), route("STM:M2", "2", [2], 1, [alert]),
                              route("STM:M2", "2", [5], 1), route("STM:M4", "4", [1], 1),
                              route("STM:B", "24", [2], 3, [alert])]},
        {"route_departures": [route("STM:1", str(n), [5 + n]) for n in range(10)]},
        {"route_departures": [None, {"global_stop_id": "STM:1"}, "x",
                              {"global_stop_id": "STM:1", "route_short_name": "24", "merged_itineraries": [
                                  {"schedule_items": [{"departure_time": t} for t in
                                                      (now + 120, True, "soon", None, -5, 1e30, now + 1e8, now + 120)]}]}]},
        {"route_departures": []},
        None,
    ]
    stop_sets = [
        [AppStop("STM:1", "24", "Sherbrooke O"), AppStop("STM:2")],
        [AppStop("STM:1")],
        [AppStop("STM:1", "24"), AppStop("STM:1", "24", "again"), AppStop("STM:M2", "2", "Metro")],
        [AppStop("STM:7", "117", "O'Brien")],
    ]
    cases = []
    for reply in replies:
        for stops in stop_sets:
            rows = A.parse_departures(reply, stops, now)
            cases.append({
                "reply": reply, "stops": [vars(s) for s in stops], "now": now,
                "rows": rows, "lines": A.parse_lines(reply, now),
                "countdown": [{"at": now + dt, "age": age, "out": A.countdown(rows, now + dt, age)}
                              for dt, age in ((0, 0), (90, 90), (900, 900), (7200, 7200), (30, 700))],
            })
    write("transit_app.json", cases)

    def local(y, mo, d, h=0, mi=0):
        return datetime.datetime(y, mo, d, h, mi)

    commute = [A.parse_window("mon-fri 06:30-09:30"), A.parse_window("mon-fri 15:30-18:30")]
    texts = ["mon-fri 06:30-09:30", "07:00-19:00", "sat,sun 10:00-14:00", "fri-mon 08:00-09:00", "00:00-24:00",
             " MON  7:00 - 9:30 ", "", "mon-fri", "funday 06:00-07:00", "09:00-08:00", "mon 25:00-26:00",
             "mon-fri-sun 06:00-07:00", "mon, 06:00-07:00", "06:00-07:00 extra", "6:0-7:00", "tue-tue 1:05-1:06"]
    windows = []
    for t in texts:
        try:
            w = A.parse_window(t)
            windows.append({"text": t, "days": sorted(w.days), "start": w.start, "end": w.end})
        except ValueError:
            windows.append({"text": t, "error": True})
    moments = [local(2026, 11, 30), local(2026, 11, 30, 8), local(2026, 11, 30, 23), local(2026, 12, 1),
               local(2026, 12, 31, 18), local(2026, 12, 14, 7, 15), local(2027, 2, 27, 16), local(2028, 2, 1, 6, 30)]
    cfg_all = A.TransitAppConfig(windows=commute, monthly_calls=1500, reserve=50, min_interval_s=180)
    seconds = [{"at": [m.year, m.month, m.day, m.hour, m.minute],
                "commute": A.window_seconds_left(commute, m), "all_day": A.window_seconds_left([], m),
                "in_commute": A.in_window(commute, m), "in_empty": A.in_window([], m),
                "interval": [A.interval(cfg_all, used, m) for used in (0, 700, 1449, 1450)]}
               for m in moments]
    write("transit_hours.json", {"windows": windows, "moments": seconds})

    html = ["Hello <b>there</b> &amp; goodbye", "a &lt;b&gt; c", "<p>Service&nbsp;perturb&eacute;\n\n sur  la ligne &#49;&#x31;</p>",
            "x" * 300, "Alert " + "<" * 5000, "<" * 9000, "plain text", "  spaced   out  ", "emoji \U0001F68C bus",
            "a <b attr='>'>tricky</b> c", "unclosed <b never ends", "Interruption de service entre Berri-UQAM et C&ocirc;te-Vertu.",
            "&#0; &#xD800; &#x110000; &#150;", "words " * 40, "ab " * 50 + "end", "&laquo;Normal&raquo; &mdash; &ndash; &hellip;"]
    write("transit_html.json", [{"in": t, "max": n, "out": net.strip_html(t, n)} for t in html for n in (120, 12, 1)])


def record_transit_stm() -> None:
    """STM: the service-status JSON and a GTFS-realtime feed of trip updates (made by Python's
    protobuf library, so the field numbers the Rust reader uses are checked against another
    implementation)."""
    from bureau.providers.common import transit_stm as M
    from google.transit import gtfs_realtime_pb2 as pb2

    now = 1_800_000_000.0

    # A GTFS-realtime feed, as STM serves it: trip updates, and entities of other kinds that the
    # reader must skip.
    feed = pb2.FeedMessage()
    feed.header.gtfs_realtime_version = "2.0"
    feed.header.incrementality = pb2.FeedHeader.FULL_DATASET
    feed.header.timestamp = int(now) - 20
    trips = [("24", [("52552", now + 200, False), ("99999", now + 260, False)]),
             ("24", [("52552", now + 12 * 60 + 5, True)]),
             ("24", [("52552", now + 25 * 60, False)]),
             ("24", [("52552", now + 40 * 60, False)]),
             ("24", [("52552", now - 90, False)]),
             ("105", [("52552", now + 7 * 60, False)]),
             ("80", [("51234", now + 59, False)]),
             ("117", [("51234", now + 130 * 60, False), ("51234", now + 99 * 60 + 59, False), ("51234", 0, False)])]
    for i, (rte, stops) in enumerate(trips):
        e = feed.entity.add()
        e.id = str(i)
        e.trip_update.trip.trip_id = f"t{i}"
        e.trip_update.trip.route_id = rte
        e.trip_update.trip.start_date = "20271215"
        e.trip_update.vehicle.id = f"v{i}"
        e.trip_update.timestamp = int(now) - 30
        for stop_id, when, use_arrival in stops:
            stu = e.trip_update.stop_time_update.add()
            stu.stop_id = stop_id
            stu.stop_sequence = 3
            (stu.arrival if use_arrival else stu.departure).time = int(when)
            stu.departure.delay = 5 if not use_arrival else 0
    e = feed.entity.add()
    e.id = "veh"
    e.vehicle.trip.trip_id = "x"
    e.vehicle.position.latitude = 45.5
    e.vehicle.position.longitude = -73.6
    e = feed.entity.add()
    e.id = "alert"
    e.alert.header_text.translation.add(text="Detour", language="en")
    (OUT / "transit").mkdir(parents=True, exist_ok=True)
    (OUT / "transit" / "stm_trip_updates.pb").write_bytes(feed.SerializeToString())
    print("wrote transit/stm_trip_updates.pb")
    stm_sets = [[M.Stop("52552", "24", "Sherbrooke O"), M.Stop("51234", label="Parc"), M.Stop("50000", "55", "Nowhere")],
                [M.Stop("52552")], [M.Stop("51234", "117")], [M.Stop("52552", "24")] * 8]
    stm_cases = [{"now": now, "stops": [vars(s) for s in stops], "expected": M.parse_departures(feed, stops, now)}
                 for stops in stm_sets]

    def alert_entry(line, en, fr=None, entities=None):
        return {"informed_entities": entities if entities is not None else [{"route_short_name": line}],
                "description_texts": [{"language": "fr", "text": fr or en}, {"language": "en", "text": en}]}

    status = [
        {"alerts": [alert_entry("1", "Normal métro service", "Service normal du métro"),
                    alert_entry("2", "<p>Service disruption between Berri-UQAM and Côte-Vertu.</p>",
                                "Interruption de service entre Berri-UQAM et Côte-Vertu."),
                    alert_entry("2", "A second, later message"),
                    alert_entry("5", "Normal métro service"),
                    alert_entry("24", "Bus 24 detour"),
                    alert_entry("4", "Elevator out of service",
                                entities=[{"route_short_name": "4"}, {"stop_code": "10118"}])]},
        {"alerts": [alert_entry("1", "Normal métro service"), alert_entry("1", "x" * 300)]},
        {"alerts": [{"informed_entities": [{"route_short_name": "2"}],
                     "header_texts": [{"language": "en", "text": "Header only"}]},
                    {"informed_entities": [{"route_short_name": "4"}],
                     "description_texts": [{"language": "fr", "text": "Seulement en français"}]},
                    {"informed_entities": [{"route_short_name": "5"}], "description_texts": []}]},
        None, [], {}, {"alerts": None}, {"alerts": ["x", {}]},
    ]
    write("transit_stm.json", {
        "departures": stm_cases,
        "status": [{"data": d, "lang": lang, "expected": M.parse_status(d, lang)}
                   for d in status for lang in ("en", "fr")],
    })


GROUPS = {"stats": record_stats, "art": record_art, "media": record_media, "transit": record_transit,
          "transit_stm": record_transit_stm}

if __name__ == "__main__":
    for g in (sys.argv[1:] or GROUPS):
        GROUPS[g]()
