"""Countdowns: days until upcoming events, from calendar feeds and the config.

Events come from two places:

- ICS feeds (the "secret address in iCal format" of a Google calendar, an
  iCloud public calendar, an Outlook ICS link...), fetched every half hour;
- dates written straight into config.toml.

Only what a countdown needs is read from a feed: each event's title and start
date. Yearly repeats (birthdays) roll forward to their next date; other
repeating events count once, from their first date.

The parsing functions take plain text and do no I/O, so tests can feed them samples.
"""

from __future__ import annotations

import logging
import time
import urllib.request
from dataclasses import dataclass, field
from datetime import date, datetime, timedelta, timezone
from typing import Any

log = logging.getLogger(__name__)

MAX_EVENTS = 6            # rows on the board
FETCH_PERIOD_S = 30 * 60


@dataclass
class CountdownConfig:
    urls: list[str] = field(default_factory=list)
    events: list[tuple[str, date]] = field(default_factory=list)   # (title, date) from the config
    days: int = 90        # how far ahead to look


def _unescape(text: str) -> str:
    out, i = [], 0
    while i < len(text):
        c = text[i]
        if c == "\\" and i + 1 < len(text):
            nxt = text[i + 1]
            out.append("\n" if nxt in "nN" else nxt)
            i += 2
        else:
            out.append(c)
            i += 1
    return " ".join("".join(out).split())


def _start_date(params: dict[str, str], value: str) -> date | None:
    """DTSTART -> the local calendar date the event starts on."""
    value = value.strip()
    try:
        if len(value) == 8:                                   # all-day: 20261215
            return datetime.strptime(value, "%Y%m%d").date()
        utc = value.endswith("Z")
        when = datetime.strptime(value.rstrip("Z")[:15], "%Y%m%dT%H%M%S")
        if utc:
            return when.replace(tzinfo=timezone.utc).astimezone().date()
        if tz := params.get("TZID"):
            try:
                from zoneinfo import ZoneInfo

                return when.replace(tzinfo=ZoneInfo(tz)).astimezone().date()
            except Exception:
                pass                                           # unknown zone: treat as local time
        return when.date()
    except ValueError:
        return None


def parse_ics(text: str, today: date) -> list[tuple[str, date]]:
    """ICS text -> (title, next date) for every event that has one today or later."""
    # A long line is folded onto following lines that start with a space or tab.
    lines: list[str] = []
    for raw in text.replace("\r\n", "\n").replace("\r", "\n").split("\n"):
        if raw[:1] in (" ", "\t") and lines:
            lines[-1] += raw[1:]
        else:
            lines.append(raw)

    events: list[tuple[str, date]] = []
    current: dict[str, Any] | None = None
    for line in lines:
        if line == "BEGIN:VEVENT":
            current = {}
        elif line == "END:VEVENT":
            if current and current.get("start") and current.get("status") != "CANCELLED":
                start: date = current["start"]
                if "FREQ=YEARLY" in current.get("rrule", "") and start < today:
                    try:
                        start = start.replace(year=today.year)
                        if start < today:
                            start = start.replace(year=today.year + 1)
                    except ValueError:                         # 29 February in a non-leap year
                        start = date(today.year + (1 if (today.month, today.day) > (2, 28) else 0), 3, 1)
                if start >= today:
                    events.append((current.get("title") or "?", start))
            current = None
        elif current is not None and ":" in line:
            head, value = line.split(":", 1)
            name, *raw_params = head.split(";")
            params = dict(p.split("=", 1) for p in raw_params if "=" in p)
            name = name.upper()
            if name == "SUMMARY":
                current["title"] = _unescape(value)
            elif name == "DTSTART":
                current["start"] = _start_date(params, value)
            elif name == "RRULE":
                current["rrule"] = value.upper()
            elif name == "STATUS":
                current["status"] = value.strip().upper()
    return events


def upcoming(events: list[tuple[str, date]], today: date, days: int) -> list[dict[str, Any]]:
    """Soonest first, within the look-ahead window, at most what the board shows."""
    limit = today + timedelta(days=days)
    seen: set[tuple[str, date]] = set()
    rows = []
    for title, when in sorted(events, key=lambda e: (e[1], e[0])):
        if not today <= when <= limit or (title, when) in seen:
            continue
        seen.add((title, when))
        rows.append({"title": title[:60], "days": (when - today).days, "date": when.isoformat()})
    return rows[:MAX_EVENTS]


class Countdowns:
    def __init__(self, config: CountdownConfig) -> None:
        self.config = config
        self._feed_events: list[tuple[str, date]] = []
        self._fetched_at = 0.0

    @property
    def capabilities(self) -> set[str]:
        return {"countdowns"} if self.config.urls or self.config.events else set()

    def _get(self, url: str) -> str:
        req = urllib.request.Request(url, headers={"User-Agent": "bureau-companion"})
        with urllib.request.urlopen(req, timeout=20) as resp:
            return resp.read().decode("utf-8", errors="replace")

    def read(self, today: date | None = None) -> dict[str, Any]:
        """Blocking (network, every half hour). Returns the `countdowns` payload."""
        today = today or date.today()
        if self.config.urls and time.monotonic() - self._fetched_at > FETCH_PERIOD_S:
            fetched: list[tuple[str, date]] = []
            ok = False
            for url in self.config.urls:
                try:
                    fetched += parse_ics(self._get(url), today)
                    ok = True
                except Exception as e:   # network, 404, not a calendar: keep what we had
                    log.warning("calendar feed failed: %s", e)
            if ok:
                self._feed_events = fetched
                self._fetched_at = time.monotonic()
        return {"events": upcoming(self._feed_events + self.config.events, today, self.config.days)}
