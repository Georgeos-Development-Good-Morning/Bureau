"""Synced lyrics for the Music page, from LRCLIB (https://lrclib.net). Opt-in.

Off unless config.toml has `[media]` `lyrics = true`. When it is on, the artist, title, album and
length of the track that is playing are sent to lrclib.net (over HTTPS) to look its lyrics up;
nothing else leaves the computer. With it off, nothing here ever touches the network.

- `parse_lrc`: LRC text -> timed lines (several timestamps per line, `[offset:]`, metadata
  tags ignored).
- `LyricsStore`: what was found, per track: in memory and in a small file next to config.toml,
  least recently used first out (MAX_TRACKS). A track with no synced lyrics is remembered too
  (MISS_TTL_S), so it is not asked about again at every play.
- `Lrclib`: the two requests (`/api/get`, then `/api/search`).
- `Lyrics`: the three together, blocking (the media feed runs it in a worker thread), with
  Backoff after a network error so a flaky link is not hammered.

Only *synced* lyrics are used. Instrumental tracks and tracks with plain (unsynced) lyrics only
show nothing: there is no line to follow, and a plain first line would just sit there.
"""

from __future__ import annotations

import bisect
import json
import logging
import math
import re
import threading
import time
import urllib.error
import urllib.parse
from dataclasses import dataclass
from itertools import islice
from pathlib import Path
from typing import Any, Callable

from ... import __version__
from . import net
from .net import Backoff, refuse_link, safe_atomic_write_text

log = logging.getLogger(__name__)

API = "https://lrclib.net/api"
USER_AGENT = f"Bureau desk display (lyrics) {__version__}"   # no repo URL: it moves, and nothing personal
MAX_TRACKS = 200               # tracks kept on disk; the least recently used go first
MISS_TTL_S = 7 * 86400.0       # a track with no synced lyrics is looked up again after this
FOUND_TTL_S = 90 * 86400.0     # ...and found lyrics are refreshed this often (they get corrected upstream)
MAX_LINES = 600                # per track
MAX_LINE_BYTES = 200           # per lyric line kept (the board cuts it again to what it shows)
MAX_CACHE_BYTES = 2 * MAX_TRACKS * MAX_LINES * (MAX_LINE_BYTES + 32)
MAX_REPLY_BYTES = 512 * 1024   # a lrclib reply is a few KB; this is generous
DURATION_SLACK_S = 3           # a search hit this far from the track's length is another recording
TIMEOUT_S = 10.0
ERROR_RETRY_S, ERROR_CAP_S = 30.0, 15 * 60.0
FILE_VERSION = 1

Line = tuple[float, str]       # (start, text): seconds into the track


@dataclass(frozen=True)
class LyricsConfig:
    enabled: bool = False
    cache: Path | None = None  # None: in memory only


@dataclass(frozen=True)
class TrackId:
    artist: str
    title: str
    album: str = ""
    duration_s: int = 0

    @property
    def key(self) -> str:
        return "\x1f".join((self.artist.strip().lower(), self.title.strip().lower(), str(int(self.duration_s))))


# ---- LRC ---------------------------------------------------------------------------------------
_TIME = re.compile(r"\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]")
_TAG = re.compile(r"^\[([A-Za-z#]+):([^\]]*)\]\s*$")
_WORD_TIME = re.compile(r"<\d{1,3}:\d{1,2}(?:[.:]\d{1,3})?>")


def parse_lrc(text: str) -> list[Line]:
    """Timed lines, in time order. `[mm:ss.xx] text`; a line with several stamps (a chorus) is
    repeated at each; `[offset:+500]` (ms; positive = the lyrics come sooner) is applied; the
    other `[ar:...]` tags and per-word `<mm:ss.xx>` stamps are dropped. Lines with no stamp
    are ignored."""
    offset = 0.0
    out: list[Line] = []
    for raw in text.splitlines():
        raw = raw.strip()
        tag = _TAG.match(raw)
        if tag and not _TIME.match(raw):
            if tag.group(1).lower() == "offset":
                try:
                    offset = int(tag.group(2).strip()) / 1000.0
                except ValueError:
                    pass
            continue
        stamps: list[float] = []
        pos = 0
        while (m := _TIME.match(raw, pos)):
            frac = m.group(3)
            stamps.append(int(m.group(1)) * 60 + int(m.group(2)) + (int(frac) / 10 ** len(frac) if frac else 0.0))
            pos = m.end()
        if not stamps:
            continue
        words = _WORD_TIME.sub("", raw[pos:])
        line = "".join(c for c in words if c.isprintable()).strip()
        line = line.encode("utf-8")[:MAX_LINE_BYTES].decode("utf-8", "ignore")
        out.extend((max(0.0, s - offset), line) for s in stamps)
    out.sort(key=lambda x: x[0])      # stable: lines at the same time keep their order
    return out[:MAX_LINES]


def line_at(lines: list[Line], position: float) -> tuple[str, str]:
    """(the line being sung at `position`, the next one with words). Before the first line the
    current one is blank and the next is the first; after the last the next is blank."""
    times = [t for t, _ in lines]
    i = bisect.bisect_right(times, position) - 1
    current = lines[i][1] if i >= 0 else ""
    nxt = next((text for _, text in lines[i + 1:] if text), "")
    return current, nxt


# ---- the cache ---------------------------------------------------------------------------------
class LyricsStore:
    """track key -> lines (or None: no synced lyrics). `get` returns (known, lines)."""

    def __init__(self, path: Path | None, clock: Callable[[], float] = time.time) -> None:
        self.path, self.clock = path, clock
        self._lock = threading.Lock()
        self._items: dict[str, dict[str, Any]] = {}      # key -> {"at", "used", "lines"}
        self._load()

    def _load(self) -> None:
        if not self.path:
            return
        try:
            refuse_link(self.path)
            with self.path.open("rb") as f:
                data = f.read(MAX_CACHE_BYTES + 1)
            if len(data) > MAX_CACHE_BYTES:
                return
            raw = json.loads(data)
            if not isinstance(raw, dict) or raw.get("v") != FILE_VERSION or not isinstance(raw.get("tracks"), dict):
                return
            for key, item in islice(raw["tracks"].items(), MAX_TRACKS):
                if not isinstance(item, dict):
                    continue
                at, used = _finite(item.get("at")), _finite(item.get("used"))
                lines = item.get("lines")
                if at is None or used is None or (lines is not None and not isinstance(lines, list)):
                    continue
                clean = None
                if lines is not None:
                    clean = []
                    for pair in islice(lines, MAX_LINES):
                        if not isinstance(pair, list) or len(pair) != 2 or not isinstance(pair[1], str):
                            continue
                        if (when := _finite(pair[0])) is not None and when >= 0:
                            clean.append((when, pair[1]))
                    clean.sort(key=lambda line: line[0])
                self._items[key] = {"at": at, "used": used, "lines": clean}
        except FileNotFoundError:
            pass
        except (OSError, ValueError, RecursionError) as e:
            log.warning("lyrics cache not read (%s: %s); starting empty", type(e).__name__, e)
            self._items = {}

    def get(self, key: str) -> tuple[bool, list[Line] | None]:
        with self._lock:
            item = self._items.get(key)
            if item is None:
                return False, None
            ttl = MISS_TTL_S if item["lines"] is None else FOUND_TTL_S
            if self.clock() - item["at"] > ttl:
                del self._items[key]
                return False, None
            if self.clock() - item["used"] > 3600:        # "used" is for eviction: no need to write it every play
                item["used"] = self.clock()
                self._save()
            return True, item["lines"]

    def put(self, key: str, lines: list[Line] | None) -> None:
        with self._lock:
            now = self.clock()
            self._items[key] = {"at": now, "used": now, "lines": lines}
            for old in sorted(self._items, key=lambda k: self._items[k]["used"])[:max(0, len(self._items) - MAX_TRACKS)]:
                del self._items[old]
            self._save()

    def __len__(self) -> int:
        return len(self._items)

    def _save(self) -> None:
        if not self.path:
            return
        data = {"v": FILE_VERSION, "tracks": {k: {"at": i["at"], "used": i["used"],
                                                  "lines": None if i["lines"] is None else [[t, s] for t, s in i["lines"]]}
                                              for k, i in self._items.items()}}
        try:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            safe_atomic_write_text(self.path, json.dumps(data, ensure_ascii=False, separators=(",", ":"),
                                                        allow_nan=False))
        except (OSError, ValueError) as e:
            log.debug("lyrics cache not written: %s", e)


# ---- LRCLIB ------------------------------------------------------------------------------------
def _finite(value: Any) -> float | None:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    try:
        result = float(value)
    except OverflowError:
        return None
    return result if math.isfinite(result) else None


class Lrclib:
    def __init__(self, http_get: Callable[..., bytes] | None = None) -> None:
        # Looked up at call time, so tests can replace `net.http_get`.
        self._get = http_get

    def _json(self, path: str, **params: Any) -> Any:
        url = f"{API}/{path}?{urllib.parse.urlencode({k: v for k, v in params.items() if v not in ('', 0, None)})}"
        get = self._get or net.http_get
        return json.loads(get(url, headers={"User-Agent": USER_AGENT}, timeout=TIMEOUT_S, max_bytes=MAX_REPLY_BYTES))

    def find(self, track: TrackId) -> list[Line] | None:
        """The track's synced lyrics, None when LRCLIB has none. Raises on network trouble
        (a 404 is "not found", not trouble)."""
        hits: list[Any] = []
        if track.album and track.duration_s:
            try:
                hits = [self._json("get", artist_name=track.artist, track_name=track.title,
                                   album_name=track.album, duration=track.duration_s)]
            except urllib.error.HTTPError as e:
                if e.code != 404:
                    raise
        if not any(self._synced(h) for h in hits):
            try:
                found = self._json("search", artist_name=track.artist, track_name=track.title)
            except urllib.error.HTTPError as e:
                if e.code != 404:
                    raise
                found = []
            hits = [h for h in found if isinstance(found, list)] if isinstance(found, list) else []
            if track.duration_s:
                near = [h for h in hits if isinstance(h, dict) and isinstance(h.get("duration"), (int, float))
                        and abs(h["duration"] - track.duration_s) <= DURATION_SLACK_S]
                hits = sorted(near, key=lambda h: abs(h["duration"] - track.duration_s))
        for hit in hits:
            text = self._synced(hit)
            if text:
                lines = parse_lrc(text)
                if any(s for _, s in lines):
                    return lines
        return None

    @staticmethod
    def _synced(hit: Any) -> str:
        if isinstance(hit, dict) and not hit.get("instrumental"):
            text = hit.get("syncedLyrics")
            if isinstance(text, str):
                return text
        return ""


# ---- all three ---------------------------------------------------------------------------------
class Lyrics:
    """`resolve(track)`: blocking. -> (done, lines): done False = could not ask now (error or backing
    off; try again later); lines None = this track has no synced lyrics."""

    def __init__(self, config: LyricsConfig, client: Lrclib | None = None,
                 clock: Callable[[], float] = time.monotonic) -> None:
        self.config = config
        self.client = client or Lrclib()
        self.store = LyricsStore(config.cache) if config.enabled else LyricsStore(None)
        self.backoff = Backoff(0.0, ERROR_RETRY_S, ERROR_CAP_S, clock)

    @property
    def enabled(self) -> bool:
        return self.config.enabled

    def ready(self) -> bool:
        """False while backing off after an error: do not start a lookup."""
        return self.backoff.ready()

    def resolve(self, track: TrackId) -> tuple[bool, list[Line] | None]:
        if not self.config.enabled or not track.title:
            return True, None
        known, lines = self.store.get(track.key)
        if known:
            return True, lines
        if not self.backoff.ready():
            return False, None
        try:
            lines = self.client.find(track)
        except Exception as e:           # network, bad JSON, a reply that is too big: not cached
            delay = self.backoff.failure()
            log.info("lyrics lookup failed (%s: %s); next try in %.0f s", type(e).__name__, e, delay)
            return False, None
        self.backoff.success()
        self.store.put(track.key, lines)
        return True, lines
