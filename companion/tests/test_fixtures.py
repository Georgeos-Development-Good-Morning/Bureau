"""The example messages in protocol/fixtures/ and the mock board's checks agree.

Each file there is one message as the companion sends it. The firmware's host tests put
every one through the board's parsers (firmware/tests/test_fixtures.c), and the simulator
draws its screens from them. Here the mock board's check for each type (`CHECKS`) must find
nothing wrong with any of them, so the three readers hold one shape per message. The checks
in turn watch what the companion's own integrations produce (the autouse fixture in
conftest.py), which closes the loop from producer to board.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from bureau import protocol
from bureau.tools.mock_board import CHECKS

FIXTURES = Path(__file__).resolve().parents[2] / "protocol" / "fixtures"
FILES = sorted(FIXTURES.glob("*/*.json"))
# Examples of what the board tolerates but a companion must not send: the mock board flags them.
TOLERATED = {"lights/all-seventeen": "at most 16 entries", "lights/all-bad-id": "the board drops"}


def test_every_message_type_has_examples_and_a_check():
    folders = {p.name for p in FIXTURES.iterdir() if p.is_dir() and p.name != "tls"}  # tls: certificates, not messages
    assert folders == set(CHECKS), "protocol/fixtures/<type>/ and mock_board.CHECKS list the same types"
    assert all(any(FIXTURES.glob(f"{name}/*.json")) for name in CHECKS)


def test_tolerated_fixtures_exist():
    assert set(TOLERATED) <= {f"{p.parent.name}/{p.stem}" for p in FILES}


@pytest.mark.parametrize("path", FILES, ids=lambda p: f"{p.parent.name}/{p.stem}")
def test_fixture_is_a_message_the_board_accepts(path: Path):
    text = path.read_text(encoding="utf-8")
    msg = protocol.decode(text)                       # the envelope: v, type, data
    assert msg.v == protocol.VERSION and msg.type == path.parent.name
    problems = CHECKS[msg.type](msg.data)
    key = f"{path.parent.name}/{path.stem}"
    if key in TOLERATED:
        assert problems and all(TOLERATED[key] in p for p in problems)
    else:
        assert problems == []
    # It survives the trip: what the companion would put on the wire reads back the same.
    assert protocol.decode(protocol.Message(msg.type, msg.data).encode()).data == json.loads(text)["data"]
    assert len(text.encode("utf-8")) <= 16 * 1024     # the board's text frame limit


def test_checks_reject_what_the_board_would_not_show():
    """Each new check has teeth: one wrong value per type."""
    assert CHECKS["stats"]({"cpu": {"load": 140}})
    assert CHECKS["stats"]({"cpu": {"load": "23"}})
    assert CHECKS["stats"]({"ram": [1, 2]})
    assert CHECKS["stats"]({"cpu": {"load": None, "temp": None}, "gpu": None}) == []
    assert CHECKS["transit"]({"lines": [{"id": "1", "status": "late"}]})
    assert CHECKS["transit"]({"departures": [{"route": "24", "minutes": [12, 3]}]})
    assert CHECKS["transit"]({"departures": [{"route": "24", "minutes": [1, 2, 3, 4]}]})
    assert CHECKS["transit"]({"departures": [{"route": str(n)} for n in range(7)]})
    assert CHECKS["transit"]({}) == []
    assert CHECKS["github"]({"weeks": ["0123456"]})
    assert CHECKS["github"]({"ci": [{"repo": "app", "status": "green"}]})
    assert CHECKS["github"]({"counts": {"prs": -1}})
    assert CHECKS["github"]({"counts": {"prs": None}}) == []
    assert CHECKS["countdowns"]({"events": [{"title": "Trip", "days": 3, "date": "3 Dec"}]})
    assert CHECKS["countdowns"]({"events": [{"title": "b", "days": 5, "date": "2026-12-04"},
                                            {"title": "a", "days": 1, "date": "2026-11-30"}]})
    assert CHECKS["countdowns"]({})
    assert CHECKS["countdowns"]({"events": [{"title": "Past", "days": -1, "date": "2026-12-01"}]})
    assert CHECKS["config"]({"shortcuts": [{"id": "x" * 24}]})
    assert CHECKS["config"]({"shortcuts": [{"id": "tab\tbed"}]})
    assert CHECKS["config"]({"shortcuts": [{"label": "No id"}]})
    assert CHECKS["config"]({"shortcuts": [{"id": "vscode"}]}) == []


def test_documented_unknown_statuses_have_examples():
    """PROTOCOL.md documents `unknown` for transit lines and CI runs: both halves see one."""
    def statuses(kind: str, key: str) -> set:
        return {item.get("status") for p in FIXTURES.glob(f"{kind}/*.json")
                for item in json.loads(p.read_text(encoding="utf-8"))["data"].get(key, [])}
    assert "unknown" in statuses("transit", "lines")
    assert "unknown" in statuses("github", "ci")
