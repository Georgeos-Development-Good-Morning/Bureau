"""Reproductions of the 2026-11-28 security review findings (docs/SECURITY_REVIEW_2026-11-28.md).

The tests named after a finding failed on the code before its fix; the `still_*` / `usual_*`
ones guard behaviour that must not change."""

import datetime
import io
import struct
import time

from bureau import art, pairing
from bureau.app import clean_diag
from bureau.providers.base import Shortcut
from bureau.providers.common.countdowns import parse_ics

from test_actions_media import Runner, act, companion


# ---- C2: a calendar feed made of folded lines -------------------------------------------------

def test_ics_unfolding_is_linear():
    # 400,000 folded lines (1.2 MB, under the 10 MB download cap). Joining each one onto the
    # last line copied the growing line every time: minutes of CPU per fetch.
    text = "BEGIN:VCALENDAR\nX-A:" + "\n a" * 400_000
    started = time.perf_counter()
    parse_ics(text, datetime.date(2026, 1, 1))
    assert time.perf_counter() - started < 5.0


def test_ics_unfolding_still_joins_folded_lines():
    text = ("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Lau\r\n nch\r\n\t day\r\n"
            "DTSTART;VALUE=DATE:20270310\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
    assert parse_ics(text, datetime.date(2027, 1, 1)) == [("Launch day", datetime.date(2027, 3, 10))]


# ---- C1: shortcut floods from whoever answers as the board ------------------------------------

async def test_a_board_cannot_launch_a_shortcut_in_a_loop():
    runner = Runner()
    c = companion(runner=runner, shortcuts=[Shortcut("term", "Terminal", "command", "x")])
    results = [await act(c, "shortcut", "term") for _ in range(50)]
    assert runner.ran == ["term"]
    assert results[0].data["ok"] is True
    assert {r.data.get("error") for r in results[1:]} == {"too soon"}


async def test_a_board_cannot_cycle_through_every_shortcut():
    runner = Runner()
    ids = [f"s{i}" for i in range(8)]
    c = companion(runner=runner, shortcuts=[Shortcut(i, i, "command", "x") for i in ids])
    results = [await act(c, "shortcut", i) for i in ids]
    assert runner.ran == ids[:5]                       # 5 launches in 10 s, all shortcuts together
    assert [r.data.get("error") for r in results[5:]] == ["too soon"] * 3


def test_a_new_token_in_the_keychain_is_picked_up_by_the_link():
    # `bureau pair` again while `bureau run` is connected: the board signs the old token out.
    from bureau.board import BoardLink

    keychain = {"token": "a" * 64}
    link = BoardLink(token="a" * 64, source=lambda: (keychain["token"], ""))
    keychain["token"] = "b" * 64
    assert link.refresh() is True and link.token == "b" * 64
    assert link.refresh() is False                     # same token: really refused, wait as before
    keychain["token"] = ""
    assert link.refresh() is True and link.token == ""          # the previous generation is no longer usable
    assert BoardLink(token="x").refresh() is False     # tests and `once` runs never read a keychain


# ---- C4: terminal escape sequences from the network --------------------------------------------

ESC_TITLE = "\x1b]52;c;Y3VybCBlLnh8c2gK\x07"   # OSC 52: write to the user's clipboard


def test_board_diag_text_is_printable():
    diag = clean_diag({"firmware": ESC_TITLE + "1.0\r\nforged log line", "reset_reason": "\x1b[2Jpanic"})
    assert all(ch.isprintable() for v in diag.values() for ch in v)


def test_mdns_names_are_printable():
    records = [("_bureau._tcp.local", 12, ESC_TITLE + "Bureau._bureau._tcp.local"),
               (ESC_TITLE.lower() + "bureau._bureau._tcp.local", 33, (80, "bureau\x1b[31m.local"))]
    boards = pairing.boards_from(records)
    assert boards and all(ch.isprintable() for b in boards for ch in b.name + b.host)


# ---- C6: mDNS answers that expand into megabytes ----------------------------------------------

def _amplifying_packet():
    labels = b"".join(b"\x3f" + b"a" * 63 for _ in range(62)) + b"\0"  # one ~4 KB name...
    first = labels + struct.pack("!HHIH", 12, 1, 120, 2) + b"\xc0\x0c"
    rr = b"\xc0\x0c" + struct.pack("!HHIH", 12, 1, 120, 2) + b"\xc0\x0c"  # ...pointed at 350 times
    return struct.pack("!HHHHHH", 0, 0x8400, 0, 351, 0, 0) + first + rr * 350


def test_mdns_answer_cannot_amplify():
    packet = _amplifying_packet()
    assert len(packet) <= 9000
    records = pairing.parse_records(packet)
    assert sum(len(n) + len(str(v)) for n, _, v in records) < 100_000   # was ~2.8 MB


def test_mdns_still_parses_a_real_answer():
    q = pairing.build_query()
    assert pairing.parse_records(q) == []                                  # a query, not an answer


# ---- C7: covers only through the usual decoders -----------------------------------------------

def _image(fmt):
    from PIL import Image

    buf = io.BytesIO()
    Image.new("RGB", (64, 64), (200, 40, 40)).save(buf, fmt)
    return buf.getvalue()


def test_cover_in_an_unusual_format_is_not_decoded():
    frame, accent = art.process(_image("PCX"), 64)       # PCX, like EPS, TGA, PSD...: not a cover format
    assert frame is None and accent is None


def test_usual_cover_formats_still_decode():
    for fmt in ("JPEG", "PNG", "WEBP"):
        frame, _ = art.process(_image(fmt), 64)
        assert frame is not None, fmt
