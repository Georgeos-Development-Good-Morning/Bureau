"""Claude Code: plan usage and what each running session is doing.

Claude Code's hooks and status line (`bureau claude-hook`, `bureau
claude-statusline`, see claude_hook.py) drop small JSON files into a spool
directory; this drains it once a second and keeps a state per session:

    UserPromptSubmit                      -> working
    PermissionRequest / Notification(permission_prompt) -> permission (detail: tool name)
    PermissionRequest(AskUserQuestion) / Notification(elicitation_dialog) -> question
    PostToolUse (after a permission or question) -> working
    Notification(idle_prompt)             -> input
    Stop                                  -> done (dropped after 10 min)
    SessionEnd                            -> removed

A session that has only started (no prompt yet) isn't shown. Sessions with no
event for 30 minutes are dropped. Usage is the latest status-line reading; a
window is dropped once it has reset.

Spool files are distrusted: bigger than 4 KB, malformed, from the future or
older than 30 minutes, they are ignored; every file is deleted once read.
"""

from __future__ import annotations

import json
import logging
import math
import os
import stat
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable

from ...claude_hook import (HOOK_EVENTS, MAX_AGE_S, MAX_FILE_BYTES, PROJECT_MAX_BYTES,
                            STATUS_EVENT, TOOL_MAX_BYTES, WINDOWS, clip_utf8, prune,
                            session_id8)

log = logging.getLogger(__name__)

MAX_SESSIONS = 4               # rows on the board
MAX_PER_TICK = 200             # spool files read per drain
MAX_SPOOL_FILES = 2000         # beyond this, the oldest are deleted unread
DONE_TTL_S = 10 * 60
RESEND_S = 60.0
FUTURE_SLACK_S = 300.0         # clock skew allowed for an event's timestamp
PRUNE_EVERY_S = 60.0
RANK = {"permission": 0, "question": 1, "input": 2, "working": 3, "done": 4}
WAITING = ("permission", "question")   # someone has to answer
QUESTION_TOOLS = frozenset({"AskUserQuestion"})
QUESTION_NOTIFICATIONS = frozenset({"elicitation_dialog", "elicitation_url_dialog"})


@dataclass
class ClaudeConfig:
    enabled: bool = False
    spool: Path | None = None   # None: paths.claude_spool_dir()


@dataclass
class _Session:
    id: str
    project: str | None
    state: str | None           # None: started, nothing to show yet
    detail: str | None
    since: float                # when it entered `state`
    last: float                 # last event of any kind


def _num(value: Any) -> float | None:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    value = float(value)
    return value if math.isfinite(value) else None


def parse_event(raw: bytes) -> dict[str, Any] | None:
    """One spool file -> a clean event, or None. Re-checks every field the hook wrote."""
    if len(raw) > MAX_FILE_BYTES:
        return None
    try:
        obj = json.loads(raw.decode("utf-8"))
    except (ValueError, UnicodeDecodeError):
        return None
    if not isinstance(obj, dict) or obj.get("v") != 1:
        return None
    ts, name = _num(obj.get("ts")), obj.get("event")
    if ts is None or not (name in HOOK_EVENTS or name == STATUS_EVENT):
        return None
    ev: dict[str, Any] = {"ts": ts, "event": name}
    sid = session_id8(obj.get("session"))
    if sid:
        ev["session"] = sid
    elif name != STATUS_EVENT:
        return None
    if isinstance(obj.get("project"), str):
        ev["project"] = clip_utf8(obj["project"], PROJECT_MAX_BYTES) or None
    if isinstance(obj.get("tool"), str):
        ev["tool"] = clip_utf8(obj["tool"], TOOL_MAX_BYTES) or None
    if isinstance(obj.get("notification_type"), str):
        ev["notification_type"] = obj["notification_type"][:32]
    limits = obj.get("rate_limits")
    if isinstance(limits, dict):
        clean = {}
        for window in WINDOWS:
            w = limits.get(window)
            if isinstance(w, dict):
                pct, resets = _num(w.get("pct")), _num(w.get("resets_at"))
                if pct is not None and resets is not None:
                    clean[window] = {"pct": min(100.0, max(0.0, pct)), "resets_at": resets}
        if clean:
            ev["rate_limits"] = clean
    return ev


class ClaudeTracker:
    def __init__(self, config: ClaudeConfig, clock: Callable[[], float] = time.time) -> None:
        self.config = config
        self.clock = clock      # wall clock: hook timestamps are wall-clock times
        self.sessions: dict[str, _Session] = {}
        self.usage: dict[str, dict[str, float]] | None = None
        self.usage_ts = 0.0
        self.last_event: float | None = None
        self._started = False
        self._last_sig: str | None = None
        self._last_sent = 0.0
        self._last_prune = float("-inf")

    @property
    def capabilities(self) -> set[str]:
        return {"claude"} if self.config.enabled else set()

    @property
    def spool(self) -> Path:
        if self.config.spool is not None:
            return self.config.spool
        from ...paths import claude_spool_dir

        return claude_spool_dir()

    def start(self) -> None:
        """Makes the spool directory (owner-only) so the hooks start writing."""
        self._started = True
        spool = self.spool
        spool.mkdir(parents=True, exist_ok=True, mode=0o700)
        if os.name == "posix" and stat.S_IMODE(spool.stat().st_mode) & 0o077:
            spool.chmod(0o700)

    # ---- spool ----------------------------------------------------------
    def drain(self, now: float, delete: bool = True) -> int:
        """Reads (and deletes) up to MAX_PER_TICK spool files, oldest first, and
        applies them. Returns how many events were applied."""
        spool = self.spool
        try:
            names = sorted(e.name for e in os.scandir(spool)
                           if e.name.endswith(".json") and not e.name.startswith("."))
        except OSError:
            return 0
        if delete and len(names) > MAX_SPOOL_FILES:
            for name in names[:len(names) - MAX_SPOOL_FILES]:
                self._unlink(spool / name)
            log.warning("claude spool had %d files; dropped the oldest", len(names))
            names = names[len(names) - MAX_SPOOL_FILES:]
        if delete and now - self._last_prune >= PRUNE_EVERY_S:
            self._last_prune = now
            prune(spool, now, temp_only=True)   # .json files are all read (and aged) below
        events = []
        for name in names[:MAX_PER_TICK]:
            path = spool / name
            raw = self._read(path)
            if delete:
                self._unlink(path)
            ev = parse_event(raw) if raw is not None else None
            if ev is None or now - ev["ts"] > MAX_AGE_S or ev["ts"] - now > FUTURE_SLACK_S:
                continue
            events.append((ev["ts"], name, ev))
        for _, _, ev in sorted(events, key=lambda e: (e[0], e[1])):
            self.apply(ev)
        return len(events)

    @staticmethod
    def _read(path: Path) -> bytes | None:
        try:
            st = path.lstat()
            if not stat.S_ISREG(st.st_mode) or st.st_size > MAX_FILE_BYTES:
                return None
            flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
            fd = os.open(path, flags)
            try:
                return os.read(fd, MAX_FILE_BYTES + 1)
            finally:
                os.close(fd)
        except OSError:
            return None

    @staticmethod
    def _unlink(path: Path) -> None:
        try:
            path.unlink()
        except OSError:
            pass

    # ---- state machine ---------------------------------------------------
    def apply(self, ev: dict[str, Any]) -> None:
        ts, name = ev["ts"], ev["event"]
        self.last_event = max(self.last_event or ts, ts)
        sid = ev.get("session")
        if name == STATUS_EVENT:
            if ev.get("rate_limits") and ts >= self.usage_ts:
                self.usage, self.usage_ts = ev["rate_limits"], ts
            if sid in self.sessions:
                self.sessions[sid].last = max(self.sessions[sid].last, ts)
            return
        if name == "SessionEnd":
            self.sessions.pop(sid, None)
            return
        s = self.sessions.get(sid)
        if s is None:
            s = self.sessions[sid] = _Session(sid, None, None, None, ts, ts)
        if ev.get("project"):
            s.project = ev["project"]
        s.last = max(s.last, ts)

        def enter(state: str, detail: str | None = None) -> None:
            if s.state != state:
                s.state, s.since, s.detail = state, ts, None
            if state == "permission" and detail:
                s.detail = detail

        if name == "UserPromptSubmit":
            enter("working")
        elif name == "PermissionRequest":
            if ev.get("tool") in QUESTION_TOOLS:
                enter("question")
            else:
                enter("permission", ev.get("tool"))
        elif name == "Notification":
            nt = ev.get("notification_type")
            if nt == "permission_prompt" and s.state != "question":
                enter("permission")
            elif nt in QUESTION_NOTIFICATIONS:
                enter("question")
            elif nt == "idle_prompt" and s.state not in WAITING:
                enter("input")
        elif name == "PostToolUse":
            if s.state in (None, *WAITING):
                enter("working")
        elif name == "Stop":
            enter("done")
        # SessionStart (also sent on resume/clear/compact) and SubagentStop: liveness only.

    def expire(self, now: float) -> None:
        for sid, s in list(self.sessions.items()):
            if now - s.last > MAX_AGE_S or (s.state == "done" and now - s.since > DONE_TTL_S):
                del self.sessions[sid]

    # ---- payload ---------------------------------------------------------
    def payload(self, now: float) -> dict[str, Any]:
        """The `claude` message's data, per PROTOCOL.md."""
        shown = [s for s in self.sessions.values() if s.state in RANK]
        # Most urgent state first; waiting ones longest-waiting first, the others newest first.
        shown.sort(key=lambda s: (RANK[s.state], s.since if RANK[s.state] <= RANK["input"] else -s.since, s.id))
        sessions = []
        for s in shown[:MAX_SESSIONS]:
            row: dict[str, Any] = {"id": s.id}
            if s.project:
                row["project"] = s.project
            row["state"] = s.state
            if s.state == "permission" and s.detail:
                row["detail"] = s.detail
            row["age_s"] = max(0, int(now - s.since))
            sessions.append(row)
        data: dict[str, Any] = {}
        usage: dict[str, Any] = {}
        for window in WINDOWS:
            w = (self.usage or {}).get(window)
            if w and w["resets_at"] > now:
                usage[window] = {"pct": int(round(w["pct"])), "resets_in_s": int(w["resets_at"] - now)}
        if usage:
            usage["age_s"] = max(0, int(now - self.usage_ts))
            data["usage"] = usage
        data["sessions"] = sessions
        return data

    @staticmethod
    def _signature(data: dict[str, Any]) -> str:
        """The payload minus the ever-changing ages, to tell a real change from time passing."""
        usage = {k: (v["pct"] if isinstance(v, dict) else None)
                 for k, v in data.get("usage", {}).items() if k != "age_s"}
        rows = [{k: v for k, v in r.items() if k != "age_s"} for r in data["sessions"]]
        return json.dumps([usage, rows], sort_keys=True)

    def update(self, now: float | None = None) -> dict[str, Any] | None:
        """Blocking (local files). The payload to send now, or None when nothing
        changed and the last one went out less than a minute ago."""
        now = self.clock() if now is None else now
        if not self._started:
            self.start()
        self.drain(now)
        self.expire(now)
        data = self.payload(now)
        sig = self._signature(data)
        if sig == self._last_sig and now - self._last_sent < RESEND_S:
            return None
        self._last_sig, self._last_sent = sig, now
        return data

    def resend(self) -> None:
        """A new connection: the next update() sends whatever the state is."""
        self._last_sig = None

    def doctor(self) -> dict[str, Any]:
        """For `bureau doctor`: a look at the spool without consuming it."""
        now = self.clock()
        spool = self.spool
        info: dict[str, Any] = {"spool": str(spool), "spool exists": spool.is_dir()}
        if not spool.is_dir():
            return info
        peek = ClaudeTracker(ClaudeConfig(True, spool), self.clock)
        peek.drain(now, delete=False)
        peek.expire(now)
        info["pending events"] = len([n for n in os.listdir(spool) if n.endswith(".json")])
        info["last event"] = (f"{int(now - peek.last_event)} s ago" if peek.last_event is not None
                              else "none in the last 30 min")
        data = peek.payload(now)
        info["sessions"] = len(data["sessions"])
        info["usage known"] = "usage" in data
        return info
