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
import re
import time
from dataclasses import dataclass, field
from datetime import date, datetime, timedelta, timezone
from typing import Any, Callable

from ...redact import redact_url
from .net import Backoff, http_get

log = logging.getLogger(__name__)

MAX_EVENTS = 6            # rows on the board
FETCH_PERIOD_S = 30 * 60
RETRY_S = 60              # first retry after a failed fetch, doubling...
RETRY_CAP_S = FETCH_PERIOD_S   # ...up to the normal period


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
    # A long line is folded onto following lines that start with a space or tab. Unfolded in
    # one pass: appending to the last line again and again copies it every time, and a hostile
    # feed of a few MB of folded lines would keep a CPU busy for minutes.
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    lines = re.sub(r"\n[ \t]", "", text).split("\n")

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


@dataclass
class _Feed:
    backoff: Backoff
    events: list[tuple[str, date]] = field(default_factory=list)


class Countdowns:
    def __init__(self, config: CountdownConfig, clock: Callable[[], float] = time.monotonic) -> None:
        self.config = config
        # One cache and one retry timer per feed: a broken feed keeps its last good
        # events and doesn't throw away the others'. Every feed starts "due", so the
        # first read fetches straight away (monotonic time starts near 0 at boot, so
        # "last fetched at 0.0" used to mean "fresh" for the first half hour).
        self._feeds = {url: _Feed(Backoff(FETCH_PERIOD_S, RETRY_S, RETRY_CAP_S, clock))
                       for url in dict.fromkeys(config.urls)}

    @property
    def capabilities(self) -> set[str]:
        return {"countdowns"} if self.config.urls or self.config.events else set()

    def _get(self, url: str) -> str:
        if url[:9].lower() == "webcal://":
            url = "https://" + url[9:]
        return http_get(url, timeout=20).decode("utf-8", errors="replace")

    def read(self, today: date | None = None) -> dict[str, Any]:
        """Blocking (network, every half hour per feed). Returns the `countdowns` payload."""
        today = today or date.today()
        events: list[tuple[str, date]] = []
        for n, (url, feed) in enumerate(self._feeds.items(), 1):
            if feed.backoff.ready():
                try:
                    feed.events = parse_ics(self._get(url), today)
                    feed.backoff.success()
                except Exception as e:   # network, 404, not a calendar: keep what we had
                    delay = feed.backoff.failure()
                    # The address is a secret; only its host goes in the log.
                    try:
                        host = redact_url(url)
                    except ValueError:
                        host = "<bad url>"
                    log.warning("calendar feed %d (%s) failed: %s; retrying in %ds",
                                n, host, type(e).__name__, delay)
            events += feed.events
        return {"events": upcoming(events + self.config.events, today, self.config.days)}
