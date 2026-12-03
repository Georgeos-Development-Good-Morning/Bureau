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


GROUPS = {"stats": record_stats, "art": record_art, "media": record_media}

if __name__ == "__main__":
    for g in (sys.argv[1:] or GROUPS):
        GROUPS[g]()
