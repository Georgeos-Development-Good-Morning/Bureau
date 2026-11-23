"""Montréal transit (STM): metro line status and next bus departures.

Two STM endpoints, both needing the free API key from the STM developer portal:

- service status ("etatservice"): JSON, one entry per alert, used for the metro lines;
- trip updates: GTFS-realtime (protobuf), the whole bus network's predictions.
  It is large, so it is fetched here on the computer and boiled down to the
  few stops in the config before anything goes to the board.

The parsing functions take plain data and do no I/O, so tests can feed them samples.
"""

from __future__ import annotations

import html
import json
import logging
import re
import time
import urllib.request
from dataclasses import dataclass, field
from typing import Any

log = logging.getLogger(__name__)

STATUS_URL = "https://api.stm.info/pub/od/i3/v2/messages/etatservice"
TRIPS_URL = "https://api.stm.info/pub/od/gtfs-rt/ic/v2/tripUpdates"

METRO_LINES = ("1", "2", "4", "5")  # green, orange, yellow, blue
STATUS_PERIOD_S = 300               # metro status changes rarely
MAX_DEPARTURES = 6                  # rows on the board
MAX_MINUTES = 3                     # upcoming times per row
MAX_TEXT = 120


@dataclass
class Stop:
    stop: str          # the code on the bus stop sign, e.g. "52552"
    route: str = ""    # bus number; empty = every route at that stop, one row each
    label: str = ""    # shown on the board, e.g. "Sherbrooke O"


@dataclass
class TransitConfig:
    api_key: str = ""
    metro: bool = True
    stops: list[Stop] = field(default_factory=list)
    lang: str = "en"


def _text(entries: Any, lang: str) -> str:
    """Pick the text in `lang` from STM's [{"language": .., "text": ..}] lists."""
    if not isinstance(entries, list):
        return ""
    by_lang = {e.get("language"): e.get("text") or "" for e in entries if isinstance(e, dict)}
    raw = by_lang.get(lang) or by_lang.get("fr") or by_lang.get("en") or ""
    plain = html.unescape(re.sub(r"<[^>]+>", " ", raw))
    return " ".join(plain.split())


def _is_normal(text: str) -> bool:
    t = text.lower()
    return t.startswith(("normal m", "service normal"))


def parse_status(data: Any, lang: str = "en") -> list[dict[str, Any]]:
    """Service-status JSON -> one entry per metro line: normal, alert (with text) or unknown."""
    found: dict[str, dict[str, Any]] = {}
    alerts = data.get("alerts") if isinstance(data, dict) else None
    if not isinstance(alerts, list):
        alerts = []
    for alert in alerts:
        if not isinstance(alert, dict):
            continue
        entities = alert.get("informed_entities") or []
        # A line-wide message names exactly one thing: the line. Messages about
        # a stop or a bus route that also mention a number are skipped.
        if len(entities) != 1 or not isinstance(entities[0], dict):
            continue
        line = str(entities[0].get("route_short_name", ""))
        if line not in METRO_LINES:
            continue
        text = _text(alert.get("description_texts"), lang) or _text(alert.get("header_texts"), lang)
        if not text:
            continue
        if _is_normal(text):
            found.setdefault(line, {"id": line, "status": "normal"})
        elif found.get(line, {}).get("status") != "alert":  # keep the first disruption
            if len(text) > MAX_TEXT:
                text = text[: MAX_TEXT - 1].rstrip() + "…"
            found[line] = {"id": line, "status": "alert", "text": text}
    return [found.get(line, {"id": line, "status": "unknown"}) for line in METRO_LINES]


def parse_departures(feed: Any, stops: list[Stop], now: float) -> list[dict[str, Any]]:
    """A GTFS-realtime FeedMessage -> upcoming departures at the configured stops."""
    wanted = {s.stop for s in stops}
    times: dict[tuple[str, str], list[int]] = {}
    for entity in feed.entity:
        if not entity.HasField("trip_update"):
            continue
        route = entity.trip_update.trip.route_id
        for stu in entity.trip_update.stop_time_update:
            if stu.stop_id not in wanted:
                continue
            when = stu.departure.time or stu.arrival.time
            minutes = int((when - now) // 60)
            if when and 0 <= minutes <= 99:
                times.setdefault((stu.stop_id, route), []).append(minutes)

    rows: list[dict[str, Any]] = []
    for s in stops:
        routes = [s.route] if s.route else sorted(r for (stop, r) in times if stop == s.stop)
        for route in routes:
            rows.append({
                "route": route,
                "label": s.label or f"#{s.stop}",
                "minutes": sorted(times.get((s.stop, route), []))[:MAX_MINUTES],
            })
    return rows[:MAX_DEPARTURES]


class StmTransit:
    def __init__(self, config: TransitConfig) -> None:
        self.config = config
        self._lines: list[dict[str, Any]] = []
        self._lines_at = 0.0
        self._pb2 = None
        if config.api_key and config.stops:
            try:
                from google.transit import gtfs_realtime_pb2

                self._pb2 = gtfs_realtime_pb2
            except ImportError:
                log.warning("bus departures need an extra package: uv sync --extra transit")

    @property
    def capabilities(self) -> set[str]:
        c = self.config
        return {"transit"} if c.api_key and (c.metro or self._pb2) else set()

    def _get(self, url: str) -> bytes:
        req = urllib.request.Request(url, headers={"apiKey": self.config.api_key})
        with urllib.request.urlopen(req, timeout=20) as resp:
            return resp.read()

    def read(self) -> dict[str, Any]:
        """Blocking (network). Returns the `transit` payload; a part that fails is left out."""
        payload: dict[str, Any] = {}
        now = time.time()
        if self.config.metro:
            if now - self._lines_at > STATUS_PERIOD_S:
                try:
                    self._lines = parse_status(json.loads(self._get(STATUS_URL)), self.config.lang)
                    self._lines_at = now
                except Exception as e:  # network, HTTP 401/429, bad JSON: try again next time
                    log.warning("STM service status failed: %s", e)
                    self._lines = []
            if self._lines:
                payload["lines"] = self._lines
        if self._pb2:
            try:
                feed = self._pb2.FeedMessage()
                feed.ParseFromString(self._get(TRIPS_URL))
                payload["departures"] = parse_departures(feed, self.config.stops, now)
            except Exception as e:
                log.warning("STM departures failed: %s", e)
        return payload
