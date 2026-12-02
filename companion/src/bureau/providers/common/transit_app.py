"""Transit departures from the Transit app's API (transitapp.com), on a small call budget.

Another source for the board's Transit tab, for people with a Transit API key instead of
an STM one. Free keys come with a monthly quota (1,500 calls), far too few to ask once a
minute, so this source spends calls carefully:

- one `stop_departures` call covers every configured stop (the API takes up to 100);
- each call asks for up to 10 departures per route, and between calls the minutes are
  counted down from those departure times, which costs nothing;
- calls happen only inside the configured hours (e.g. weekday commutes), spread evenly
  over what is left of the month, and never more often than every `min_interval_s`;
- the count of calls this month, the last call and its departures are kept in a small
  file next to config.toml, so a restart (or `bureau doctor`) doesn't spend the budget again.

Metro line status comes free with the same call: each route in the reply carries its
service alerts, so a metro station among the stops gives that line's status.

The parsing and scheduling functions take plain data and do no I/O, so tests can feed them samples.
"""

from __future__ import annotations

import datetime
import errno
import json
import logging
import math
import os
import re
import stat
import time
import urllib.parse
from contextlib import contextmanager
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable

from ...protocol import printable
from .net import Backoff, http_get, is_link, refuse_link, safe_atomic_write_text, strip_html

log = logging.getLogger(__name__)

API = "https://external.transitapp.com/v4/public/"
METRO_LINES = ("1", "2", "4", "5")
METRO_ROUTE_TYPE = 1               # GTFS route_type for a subway
MAX_DEPARTURES = 6                 # rows on the board
MAX_MINUTES = 3                    # upcoming times per row
MAX_TEXT = 120
PER_ROUTE = 10                     # departures asked for per route and direction (the API's maximum)
KEEP_S = 3 * 3600                  # a reading older than this is dropped (its times are long gone)
FRESH_S = 10 * 60                  # a row with nothing left is shown empty ("nothing coming") only this long
LINES_STALE_S = 45 * 60            # metro status from an older call isn't shown
RETRY_CAP_S = 15 * 60
DAYS = ("mon", "tue", "wed", "thu", "fri", "sat", "sun")
MAX_TIMESTAMP = 253_402_300_799    # last second of year 9999


@dataclass
class AppStop:
    stop: str          # Transit's global stop id, e.g. "STM:12345" (`bureau transit-find` shows it)
    route: str = ""    # route short name; empty = every route at that stop, one row each
    label: str = ""    # shown on the board; empty = the stop's name


@dataclass(frozen=True)
class Window:
    """Days of the week (0 = Monday) and minutes after midnight, local time; end > start."""
    days: frozenset[int]
    start: int
    end: int


@dataclass
class TransitAppConfig:
    api_key: str = ""
    stops: list[AppStop] = field(default_factory=list)
    windows: list[Window] = field(default_factory=list)   # empty = all day, every day
    monthly_calls: int = 1500
    reserve: int = 50                  # left unspent for `bureau transit-find` and retries
    min_interval_s: float = 180
    metro: bool = True
    state: Path | None = None          # where the budget and the last reading are kept


# ---- the configured hours -------------------------------------------------------------

def parse_window(text: str) -> Window:
    """'mon-fri 06:30-09:30', 'sat,sun 10:00-14:00' or '07:00-19:00' (every day)."""
    m = re.fullmatch(r"\s*(?:([a-z,\-]+)\s+)?(\d{1,2}):(\d{2})\s*-\s*(\d{1,2}):(\d{2})\s*", text.lower())
    if not m:
        raise ValueError(f"transit hours {text!r}: expected something like 'mon-fri 06:30-09:30'")
    days: set[int] = set()
    for part in (m.group(1) or "mon-sun").split(","):
        a, _, b = part.partition("-")
        if a not in DAYS or (b and b not in DAYS):
            raise ValueError(f"transit hours {text!r}: days are mon, tue, wed, thu, fri, sat, sun")
        i, j = DAYS.index(a), DAYS.index(b or a)
        days.update(range(i, j + 1) if i <= j else [*range(i, 7), *range(0, j + 1)])
    start, end = int(m.group(2)) * 60 + int(m.group(3)), int(m.group(4)) * 60 + int(m.group(5))
    if not (0 <= start < end <= 24 * 60):
        raise ValueError(f"transit hours {text!r}: the end must be after the start, on the same day")
    return Window(frozenset(days), start, end)


def in_window(windows: list[Window], when: datetime.datetime) -> bool:
    if not windows:
        return True
    minute = when.hour * 60 + when.minute
    return any(when.weekday() in w.days and w.start <= minute < w.end for w in windows)


def window_seconds_left(windows: list[Window], now: datetime.datetime) -> float:
    """Seconds inside the windows from `now` to the end of the month (local time)."""
    first_next = (now.replace(day=28) + datetime.timedelta(days=4)).replace(day=1, hour=0, minute=0,
                                                                            second=0, microsecond=0)
    if not windows:
        return (first_next - now).total_seconds()
    total = 0.0
    day = now.replace(hour=0, minute=0, second=0, microsecond=0)
    while day < first_next:
        for w in windows:
            if day.weekday() not in w.days:
                continue
            start = max(day + datetime.timedelta(minutes=w.start), now)
            end = day + datetime.timedelta(minutes=w.end)
            if end > start:
                total += (end - start).total_seconds()
        day += datetime.timedelta(days=1)
    return total


def interval(cfg: TransitAppConfig, calls_used: int, now: datetime.datetime) -> float | None:
    """Seconds between calls that spreads what is left of the budget over the window time
    left this month; None when the budget is spent."""
    left = cfg.monthly_calls - cfg.reserve - calls_used
    if left <= 0:
        return None
    return max(cfg.min_interval_s, window_seconds_left(cfg.windows, now) / left)


# ---- parsing --------------------------------------------------------------------------

def _active(alert: dict[str, Any], now: float) -> bool:
    periods = alert.get("active_periods") or []
    if not periods:
        return True
    for p in periods:
        if isinstance(p, dict):
            start, end = p.get("start"), p.get("end")
            if (start is None or start <= now) and (end is None or now < end):
                return True
    return False


def _clean(text: Any) -> str:
    return strip_html(text, MAX_TEXT) if isinstance(text, str) else ""


def _timestamp(value: Any) -> bool:
    return (isinstance(value, (int, float)) and not isinstance(value, bool)
            and 0 <= value <= MAX_TIMESTAMP and math.isfinite(value))


def parse_departures(data: Any, stops: list[AppStop], now: float) -> list[dict[str, Any]]:
    """A `stop_departures` reply -> one row per configured stop and route, with the departure
    times themselves (`times`, UNIX seconds, soonest first) so they can be counted down later."""
    routes = data.get("route_departures") if isinstance(data, dict) else None
    found: dict[tuple[str, str], list[float]] = {}
    names: dict[str, str] = {}
    order: dict[str, list[str]] = {}
    for rd in routes if isinstance(routes, list) else []:
        if not isinstance(rd, dict):
            continue
        stop, route = str(rd.get("global_stop_id", "")), str(rd.get("route_short_name", ""))
        if not stop or not route:
            continue
        times = found.setdefault((stop, route), [])
        if route not in order.setdefault(stop, []):
            order[stop].append(route)
        for mi in rd.get("merged_itineraries") or []:
            if not isinstance(mi, dict):
                continue
            closest = mi.get("closest_stop")
            if isinstance(closest, dict) and closest.get("stop_name"):
                names.setdefault(stop, str(closest["stop_name"]))
            for item in mi.get("schedule_items") or []:
                if not isinstance(item, dict) or item.get("is_cancelled"):
                    continue
                when = item.get("departure_time")
                if _timestamp(when) and now - 60 <= when <= now + KEEP_S:
                    times.append(float(when))

    rows: list[dict[str, Any]] = []
    for s in stops:
        wanted = [s.route] if s.route else order.get(s.stop, [])
        for route in wanted:
            rows.append({"route": route, "label": s.label or names.get(s.stop) or s.stop,
                         "times": sorted(set(found.get((s.stop, route), [])))})
    return rows[:MAX_DEPARTURES]


def parse_lines(data: Any, now: float) -> list[dict[str, Any]]:
    """Metro lines found in a `stop_departures` reply: alert (with its text) or normal.
    Only the lines whose stations were asked about are known."""
    routes = data.get("route_departures") if isinstance(data, dict) else None
    found: dict[str, dict[str, Any]] = {}
    for rd in routes if isinstance(routes, list) else []:
        if not isinstance(rd, dict) or rd.get("route_type") != METRO_ROUTE_TYPE:
            continue
        line = str(rd.get("route_short_name", ""))
        if line not in METRO_LINES:
            continue
        alerts = [a for a in rd.get("alerts") or [] if isinstance(a, dict) and _active(a, now)]
        text = next((t for a in alerts if (t := _clean(a.get("title")) or _clean(a.get("description")))), "")
        if text:
            found[line] = {"id": line, "status": "alert", "text": text}
        else:
            found.setdefault(line, {"id": line, "status": "normal"})
    return [found[line] for line in METRO_LINES if line in found]


def countdown(rows: list[dict[str, Any]], now: float, age: float = 0) -> list[dict[str, Any]]:
    """Rows with absolute `times` -> the board's rows: up to 3 whole minutes from `now`.
    A row whose known departures have all gone is left out once the reading is older than
    FRESH_S: by then an empty row would say "nothing coming" without knowing it."""
    out = []
    for row in rows:
        minutes = [int((t - now) // 60) for t in row.get("times", []) if t >= now]
        if not minutes and age > FRESH_S:
            continue
        out.append({"route": row["route"], "label": row["label"],
                    "minutes": [m for m in minutes if m <= 99][:MAX_MINUTES]})
    return out


# ---- the source -----------------------------------------------------------------------

@contextmanager
def _state_lock(path: Path | None):
    if path is None:
        yield
        return
    lock = path.with_name(path.name + ".lock")
    lock.parent.mkdir(parents=True, exist_ok=True)
    refuse_link(lock)
    fd = os.open(lock, os.O_RDWR | os.O_CREAT | getattr(os, "O_NOFOLLOW", 0), 0o600)
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or is_link(info):
            raise OSError("invalid Transit budget lock")
        deadline = time.monotonic() + 2
        while True:
            try:
                if os.name == "nt":
                    import msvcrt

                    msvcrt.locking(fd, msvcrt.LK_NBLCK, 1)
                else:
                    import fcntl

                    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except OSError as e:
                if e.errno not in (errno.EACCES, errno.EAGAIN, errno.EDEADLK) or time.monotonic() >= deadline:
                    raise
                time.sleep(0.02)
        yield
    finally:
        os.close(fd)     # releases the OS lock, including on error


class TransitApp:
    def __init__(self, config: TransitAppConfig, clock: Callable[[], float] = time.time,
                 fetch: Callable[[str, dict[str, str]], bytes] | None = None) -> None:
        self.config = config
        self.clock = clock
        self._fetch = fetch or (lambda url, headers: http_get(url, headers=headers, timeout=20,
                                                              max_bytes=8 * 2**20, allow_redirects=False))
        self._backoff = Backoff(0, 60, RETRY_CAP_S, time.monotonic)
        self._month = ""
        self._calls = 0
        self._last_call = 0.0
        self._rows: list[dict[str, Any]] = []
        self._lines: list[dict[str, Any]] = []
        self._fetched_at = 0.0
        try:
            with _state_lock(self.config.state):
                self._load()
        except OSError as e:
            log.debug("transit budget not read: %s", type(e).__name__)

    @property
    def capabilities(self) -> set[str]:
        return {"transit"} if self.config.api_key and self.config.stops else set()

    # The budget and the last reading, kept next to config.toml.
    def _load(self) -> None:
        path = self.config.state
        if not path:
            return
        try:
            refuse_link(path)
            s = json.loads(path.read_text(encoding="utf-8"))
        except FileNotFoundError:
            return
        except (ValueError, RecursionError):
            log.warning("transit: ignoring invalid saved state in %s", path.name)
            return
        if not isinstance(s, dict):
            return
        month, calls = s.get("month"), s.get("calls")
        if isinstance(month, str) and isinstance(calls, int) and not isinstance(calls, bool) and calls >= 0:
            self._month, self._calls = month, calls
        self._last_call = s["last_call"] if _timestamp(s.get("last_call")) else 0.0
        self._fetched_at = s["fetched_at"] if _timestamp(s.get("fetched_at")) else 0.0
        rows = s.get("rows")
        self._rows = []
        for row in rows[:MAX_DEPARTURES] if isinstance(rows, list) else []:
            if not isinstance(row, dict) or not all(isinstance(row.get(k), str) for k in ("route", "label")):
                continue
            times = row.get("times")
            self._rows.append({"route": row["route"], "label": row["label"],
                               "times": [t for t in times if _timestamp(t)
                                         and self._fetched_at - 60 <= t <= self._fetched_at + KEEP_S]
                               if isinstance(times, list) else []})
        lines = s.get("lines")
        self._lines = []
        for line in lines[:len(METRO_LINES)] if isinstance(lines, list) else []:
            if (not isinstance(line, dict) or line.get("id") not in METRO_LINES
                    or line.get("status") not in ("alert", "normal")):
                continue
            clean = {"id": line["id"], "status": line["status"]}
            if isinstance(line.get("text"), str):
                clean["text"] = line["text"][:MAX_TEXT]
            self._lines.append(clean)

    def _save(self) -> None:
        path = self.config.state
        if not path:
            return
        data = {"month": self._month, "calls": self._calls, "last_call": self._last_call,
                "fetched_at": self._fetched_at, "rows": self._rows, "lines": self._lines}
        safe_atomic_write_text(path, json.dumps(data, allow_nan=False))

    def _count_call(self, now: float) -> None:
        month = datetime.datetime.fromtimestamp(now).strftime("%Y-%m")
        if month != self._month:
            self._month, self._calls = month, 0
        self._calls += 1
        self._last_call = now

    @property
    def calls_this_month(self) -> int:
        month = datetime.datetime.fromtimestamp(self.clock()).strftime("%Y-%m")
        return self._calls if month == self._month else 0

    def get(self, endpoint: str, params: dict[str, Any]) -> Any:
        """One API call, counted against the month's budget whether it works or not."""
        with _state_lock(self.config.state):
            self._load()
            now = self.clock()
            if self.calls_this_month >= self.config.monthly_calls:
                raise ValueError("Transit monthly budget exhausted")
            self._count_call(now)
            self._save()
        return self._request(endpoint, params)

    def _request(self, endpoint: str, params: dict[str, Any]) -> Any:
        url = API + endpoint + "?" + urllib.parse.urlencode(params)
        # The key travels in a header, never in the URL, so it can't end up in a log line.
        return json.loads(self._fetch(url, {"apiKey": self.config.api_key, "Accept-Language": "en"}))

    def due(self, now: float) -> bool:
        local = datetime.datetime.fromtimestamp(now)
        if not in_window(self.config.windows, local):
            return False
        calls = self._calls if local.strftime("%Y-%m") == self._month else 0
        every = interval(self.config, calls, local)
        return every is not None and now - self._last_call >= every

    def read(self) -> dict[str, Any]:
        """Blocking (network) when a call is due. Returns the `transit` payload, counted down
        from the last reading."""
        now = self.clock()
        if self.capabilities and self._backoff.ready():
            try:
                self._refresh(now)
            except Exception as e:  # network, HTTP 401/429, bad JSON: back off, keep the last copy
                delay = self._backoff.failure()
                log.warning("Transit departures failed: %s; retrying in %ds at the earliest", e, delay)
        payload: dict[str, Any] = {}
        age = now - self._fetched_at
        if self._lines and age <= LINES_STALE_S:
            payload["lines"] = self._lines
        rows = countdown(self._rows, now, age) if age <= KEEP_S else []
        if rows:
            payload["departures"] = rows
        return payload

    def _refresh(self, now: float) -> None:
        if not self.due(now):
            return
        with _state_lock(self.config.state):
            self._load()
            now = self.clock()
            if not self.due(now):
                return
            self._count_call(now)
            self._save()
        data = self._request("stop_departures", {
            "global_stop_ids": ",".join(dict.fromkeys(s.stop for s in self.config.stops)),
            "max_num_departures": PER_ROUTE, "remove_cancelled": "true",
            "exclude_terminal_arrivals": "true"})
        rows = parse_departures(data, self.config.stops, now)
        lines = parse_lines(data, now) if self.config.metro else []
        with _state_lock(self.config.state):
            self._load()    # keep reservations made while the HTTP request was in flight
            if now >= self._fetched_at:
                self._rows, self._lines, self._fetched_at = rows, lines, now
                self._save()
        self._backoff.success()


def find_stops(source: TransitApp, lat: float, lon: float, radius: int = 400) -> list[dict[str, Any]]:
    """Stops near a place with the routes at each: two calls (`nearby_stops`, then one
    `stop_departures` for all of them). For `bureau transit-find`."""
    data = source.get("nearby_stops", {"lat": lat, "lon": lon, "max_distance": min(1500, radius)})
    stops = [s for s in (data.get("stops") or []) if isinstance(s, dict) and s.get("global_stop_id")][:20]
    if not stops:
        return []
    ids = [str(s["global_stop_id"]) for s in stops]
    deps = source.get("stop_departures", {"global_stop_ids": ",".join(ids), "max_num_departures": 1})
    routes: dict[str, list[str]] = {}
    for rd in deps.get("route_departures") or []:
        if isinstance(rd, dict) and rd.get("route_short_name"):
            routes.setdefault(str(rd.get("global_stop_id")), []).append(printable(rd["route_short_name"], 32))
    return [{"id": printable(s["global_stop_id"], 120), "name": printable(s.get("stop_name", ""), 120),
             "code": printable(s.get("stop_code") or "", 32), "metres": int(s.get("distance") or 0),
             "routes": routes.get(str(s["global_stop_id"]), [])} for s in stops]
