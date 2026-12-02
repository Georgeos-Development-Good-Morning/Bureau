"""Claude Code token totals for the Agents page: today, the last 7 days and the top models.

Claude Code writes one JSONL transcript per session under ~/.claude/projects/. Each assistant
message carries the API's `usage` object. This reads them incrementally (a byte offset per
file, only complete lines) and keeps nothing but token counts per local day and model name:
message text, tool output, prompts and file paths are never kept or sent.

The transcript format is not a documented API, so everything is best-effort: junk lines and
unknown shapes are skipped, and with no transcripts at all `snapshot()` says None, which hides
the widget on the board (never a row of zeros).

What counts: input + output + cache-creation tokens. Cache *reads* are left out: Claude Code
re-reads its context on every turn, which would make the totals thousands of times bigger than
what was actually written or asked.

The shape of this follows deskhub's companion/deskhub/claude_usage.py
(https://github.com/zacharyinserra/deskhub, MIT, (c) 2026 Zachary Inserra), reduced to
counts and re-written for Bureau.
"""

from __future__ import annotations

import datetime as dt
import json
import logging
import os
import re
import stat
import threading
import time
from collections import OrderedDict
from pathlib import Path
from typing import Any, Callable

from .net import is_link, refuse_link

log = logging.getLogger(__name__)

DAYS = 7
MAX_MODELS = 3
MODEL_MAX_BYTES = 15
REFRESH_S = 30.0
MAX_LINE_BYTES = 16 << 20       # a line bigger than this is a tool result, not a usage record
MAX_TOKENS = 10**10             # one message; anything bigger is garbage
SEEN_MAX = 40000
SEEN_PART_MAX = 128
READ_SIZE = 65536


def default_root() -> Path:
    base = os.environ.get("CLAUDE_CONFIG_DIR")
    return (Path(base) if base else Path.home() / ".claude") / "projects"


def friendly_model(raw: str) -> str:
    """`claude-opus-4-5-20251101` -> `Opus 4.5`, `claude-3-5-haiku-20241022` -> `Haiku 3.5`.
    Names it can't read are cut to 15 bytes as they are."""
    raw = raw[:128]
    name = raw.strip().lower()
    name = re.sub(r"^(anthropic[./])?(claude[-_])?", "", name)
    name = re.sub(r"[-_]?(\d{8}|latest)$", "", name)          # the snapshot date
    name = re.sub(r"\[.*?\]$", "", name)                       # "[1m]"
    m = re.fullmatch(r"([a-z]+)-(\d+)(?:-(\d{1,2}))?", name) or re.fullmatch(r"([a-z]+)", name)
    if m:
        family, *ver = m.groups()
        text = family.title() + (" " + ".".join(v for v in ver if v) if any(ver) else "")
    else:
        m = re.fullmatch(r"(\d+)(?:-(\d{1,2}))?-([a-z]+)", name)    # claude-3-5-haiku
        if m:
            text = m.group(3).title() + " " + ".".join(v for v in m.groups()[:2] if v)
        else:
            text = raw.strip()
    text = "".join(c for c in text if c.isprintable())
    return text.encode("utf-8", errors="ignore")[:MODEL_MAX_BYTES].decode("utf-8", errors="ignore").rstrip()


def _count(value: Any) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        return 0
    return min(value, MAX_TOKENS)


class TokenStats:
    def __init__(self, root: Path | None = None, clock: Callable[[], float] = time.time) -> None:
        self.root = root if root is not None else default_root()
        self.clock = clock
        self._offsets: dict[str, tuple[tuple[int, int], int, bool]] = {}
        self._seen: OrderedDict[tuple[str, str], int] = OrderedDict()   # message key -> day
        self._days: dict[int, dict[str, int]] = {}          # local date ordinal -> {model: tokens}
        self._found = False
        self._lock = threading.Lock()
        self._thread: threading.Thread | None = None
        self._next = float("-inf")

    # ---- reading --------------------------------------------------------------
    def scan(self) -> None:
        """Reads what the transcripts gained since the last scan. Blocking (local files)."""
        root = self.root
        try:
            refuse_link(root)
            if not root.is_dir():
                self._offsets.clear()
                return
        except OSError:
            self._offsets.clear()
            return
        cutoff = self.clock() - (DAYS + 1) * 86400
        current = set()
        for path in root.glob("**/*.jsonl"):
            try:
                st = path.lstat()
                if is_link(st) or not stat.S_ISREG(st.st_mode) or st.st_mtime < cutoff:
                    continue
                for parent in path.parents:
                    refuse_link(parent)
                    if parent == root:
                        break
            except OSError:
                continue
            key = str(path)
            current.add(key)
            identity = st.st_dev, st.st_ino
            previous, start, discard = self._offsets.get(key, (identity, 0, False))
            if previous != identity or st.st_size < start:
                start, discard = 0, False
            if st.st_size > start:
                self._read(path, key, identity, start, discard)
        self._offsets = {key: state for key, state in self._offsets.items() if key in current}
        self._prune()

    def _open(self, path: Path) -> int:
        flags = (os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
                 | getattr(os, "O_NONBLOCK", 0))
        if os.name != "posix" or os.open not in os.supports_dir_fd:
            return os.open(path, flags)
        # Anchor each step to its opened parent so directory swaps can't redirect the open.
        dir_flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
        parent = os.open(self.root, dir_flags)
        try:
            for name in path.relative_to(self.root).parts[:-1]:
                directory = os.open(name, dir_flags, dir_fd=parent)
                os.close(parent)
                parent = directory
            return os.open(path.name, flags, dir_fd=parent)
        finally:
            os.close(parent)

    def _read(self, path: Path, key: str, identity: tuple[int, int], start: int, discard: bool) -> None:
        pos = complete = start
        pending = bytearray()
        try:
            with os.fdopen(self._open(path), "rb") as f:
                st = os.fstat(f.fileno())
                if not stat.S_ISREG(st.st_mode) or (st.st_dev, st.st_ino) != identity:
                    return
                f.seek(start)
                while chunk := f.read(READ_SIZE):
                    begin = 0
                    while begin < len(chunk):
                        newline = chunk.find(b"\n", begin)
                        end = len(chunk) if newline == -1 else newline + 1
                        if not discard:
                            if len(pending) + end - begin > MAX_LINE_BYTES:
                                pending.clear()
                                discard = True
                            else:
                                pending.extend(chunk[begin:end])
                        pos += end - begin
                        if newline != -1:
                            if not discard:
                                self.ingest(pending)
                                pending.clear()
                            discard = False
                            complete = pos
                        begin = end
        except OSError:
            pass
        # Only an oversized partial line can be skipped without losing a future usage entry.
        self._offsets[key] = identity, pos if discard else complete, discard

    def ingest(self, line: bytes) -> None:
        """One transcript line: counts it if it is an assistant message with token usage."""
        if b'"usage"' not in line:
            return
        try:
            obj = json.loads(line)
        except (ValueError, RecursionError):
            return
        if not isinstance(obj, dict) or obj.get("type") != "assistant":
            return
        msg = obj.get("message")
        if not isinstance(msg, dict) or not isinstance(msg.get("usage"), dict):
            return
        model = msg.get("model")
        if not isinstance(model, str) or not model or model.startswith("<"):    # "<synthetic>"
            return
        stamp = obj.get("timestamp")
        try:
            when = dt.datetime.fromisoformat(stamp.replace("Z", "+00:00"))
            day = when.astimezone().date().toordinal()
        except (AttributeError, ValueError, OverflowError, OSError):
            return
        usage = msg["usage"]
        total = (_count(usage.get("input_tokens")) + _count(usage.get("output_tokens"))
                 + _count(usage.get("cache_creation_input_tokens")))
        # The same response is written more than once while it streams: the first line counts.
        mid, rid = msg.get("id"), obj.get("requestId")
        with self._lock:
            if (isinstance(mid, str) and len(mid) <= SEEN_PART_MAX
                    and isinstance(rid, str) and len(rid) <= SEEN_PART_MAX):
                seen = (mid, rid)
                if seen in self._seen:
                    return
                self._seen[seen] = day
                if len(self._seen) > SEEN_MAX:
                    self._seen.popitem(last=False)
            self._found = True
            per = self._days.setdefault(day, {})
            label = friendly_model(model)
            per[label] = per.get(label, 0) + total

    def _prune(self) -> None:
        today = dt.date.fromtimestamp(self.clock()).toordinal()
        with self._lock:
            for day in [d for d in self._days if d <= today - DAYS - 1]:
                del self._days[day]
            self._seen = OrderedDict((k, d) for k, d in self._seen.items() if d > today - DAYS - 1)

    # ---- in the background -----------------------------------------------------
    def update(self, now: float | None = None) -> None:
        """Starts a scan in a thread when one is due and none is running (the first one can read
        a lot); never blocks."""
        now = self.clock() if now is None else now
        if now < self._next or (self._thread is not None and self._thread.is_alive()):
            return
        self._next = now + REFRESH_S
        self._thread = threading.Thread(target=self._scan_quietly, name="claude-tokens", daemon=True)
        self._thread.start()

    def _scan_quietly(self) -> None:
        try:
            self.scan()
        except Exception as e:      # a broken transcript must not stop anything else
            log.debug("token scan failed: %s", type(e).__name__)

    # ---- result ----------------------------------------------------------------
    def snapshot(self, now: float | None = None) -> dict[str, Any] | None:
        """`{"days": [7 totals, oldest first, the last is today], "models": [{"name", "tokens"}, ...]}`
        for the `claude` message, or None when no transcript has been read or none holds anything from
        the last week (the board hides it)."""
        now = self.clock() if now is None else now
        with self._lock:
            if not self._found:
                return None
            today = dt.date.fromtimestamp(now).toordinal()
            days = [sum(self._days.get(d, {}).values()) for d in range(today - DAYS + 1, today + 1)]
            models: dict[str, int] = {}
            for d in range(today - DAYS + 1, today + 1):
                for name, n in self._days.get(d, {}).items():
                    models[name] = models.get(name, 0) + n
        if not any(days):
            return None         # nothing in the last week: an empty chart says nothing
        top = sorted(((n, name) for name, n in models.items() if n > 0), key=lambda t: (-t[0], t[1]))[:MAX_MODELS]
        out: dict[str, Any] = {"days": days}
        if top:
            out["models"] = [{"name": name, "tokens": n} for n, name in top]
        return out
