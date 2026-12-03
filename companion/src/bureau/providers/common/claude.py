"""AI agents (the `claude` integration): plan usage and what each running session is doing.

Sessions come from Claude Code and from other AI tools that feed the same hook (omp, via
`bureau omp-setup`); each is sent with its `agent` name ("Claude" when the hook names none).
Plan usage is Claude Code's.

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

Pace: from the readings it keeps, each plan window says whether it reaches 100 % before it
resets (`eta_s`) or lasts (`lasts`). "Done" alerts wait `done_delay_s` before the lights flash;
a session whose terminal is in front is acknowledged (see take_alerts, payload). "Show on PC"
raises a session's terminal window (show).

Spool files are distrusted: bigger than 4 KB, malformed, from the future or
older than 30 minutes, they are ignored; every file is deleted once read.
"""

from __future__ import annotations

import json
import logging
import math
import os
import stat
import threading
import time
from dataclasses import dataclass
from itertools import islice
from pathlib import Path
from typing import Any, Callable

from ... import window_focus
from ...claude_hook import (AGENT_MAX_BYTES, HOOK_EVENTS, MAX_AGE_S, MAX_FILE_BYTES, MAX_SPOOL_SCAN,
                            PIDS_MAX, PROJECT_MAX_BYTES, STATUS_EVENT, TOOL_MAX_BYTES, WINDOWS,
                            clip_utf8, prune, session_id8)
from ..base import ActionError
from .claude_tokens import TokenStats
from .net import is_link, refuse_link, safe_atomic_write_text

log = logging.getLogger(__name__)

MAX_SESSIONS = 4               # rows on the board
MAX_PER_TICK = 200             # spool files read per drain
MAX_SPOOL_FILES = 2000         # beyond this, the oldest are deleted unread
DONE_TTL_S = 10 * 60
IDLE_MAX_AGE_S = 8 * 3600      # a session waiting for you stays this long without an event
ALERT_FRESH_S = 60.0           # a light alert for a wait older than this (replayed) is skipped
RESEND_S = 60.0
FUTURE_SLACK_S = 300.0         # clock skew allowed for an event's timestamp
PRUNE_EVERY_S = 60.0
RANK = {"permission": 0, "question": 1, "input": 2, "working": 3, "done": 4}
WAITING = ("permission", "question")   # someone has to answer
QUESTION_TOOLS = frozenset({"AskUserQuestion"})
QUESTION_NOTIFICATIONS = frozenset({"elicitation_dialog", "elicitation_url_dialog"})
DEFAULT_AGENT = "Claude"  # sessions whose hook doesn't name its tool (Claude Code's own hooks)
USAGE_SOURCE_PERIOD_S = 120.0  # how often another usage source (omp) is asked
MODEL_WINDOW = "seven_day_model"   # a weekly limit on one model (Claude's "Fable"); only omp reports it

# (when read, {window: {pct, resets_at[, label]}})
UsageReading = tuple[float, dict[str, dict[str, Any]]]


@dataclass
class ClaudeConfig:
    enabled: bool = False
    spool: Path | None = None   # None: paths.claude_spool_dir()
    omp_usage: bool = False     # also read the plan usage omp keeps (config.toml: on unless false)
    # Where sessions and usage are kept between companion restarts (config.toml loading sets
    # it next to the spool); None: in memory only.
    state: Path | None = None
    # When a session starts needing you, these Govee lights turn red for 5 s, then back to their
    # own colour (config.toml `flash_lights`), for these states (`flash_on`: "permission",
    # "question", "input" = its turn ended).
    flash_lights: tuple[str, ...] = ()
    flash_on: tuple[str, ...] = ("permission", "question", "input")
    # The current session (5-hour window) reaching this % turns the same lights red, once per
    # window (config.toml `usage_alert_pct`, 90 by default with flash_lights); 0: never.
    usage_alert_pct: int = 0
    # A session whose turn ended (state `input`) flashes the lights only if it is still waiting
    # this many seconds later and its terminal isn't in front (config.toml `done_delay_s`);
    # permission requests and questions flash at once. 0: no wait.
    done_delay_s: float = 30.0
    # Read the transcripts under ~/.claude/projects for the token totals (config.toml `token_stats`).
    token_stats: bool = True


@dataclass
class _Session:
    id: str
    project: str | None
    state: str | None           # None: started, nothing to show yet
    detail: str | None
    since: float                # when it entered `state`
    last: float                 # last event of any kind
    agent: str | None = None    # which AI tool ("omp"); None: Claude Code
    pids: list[int] | None = None   # the hook's parent processes, nearest first (window_focus)
    acked: float | None = None  # the `since` of a state whose terminal was in front: no longer news
    pid_times: dict[str, int] | None = None  # Windows creation time for each usable PID


# How a window's pace is read (see forecast()): its length, how far back the recent rate looks,
# how much history that needs, and (without any) how far into the window the average starts to count.
PACE = {"five_hour": (5 * 3600, 90 * 60, 10 * 60, 20 * 60),
        "seven_day": (7 * 86400, 24 * 3600, 2 * 3600, 6 * 3600)}
PACE_STALE_S = 15 * 60         # a reading older than this says nothing about the pace now
HISTORY_MAX = 240              # readings kept per window
HISTORY_EVERY_S = 60.0         # at most one reading a minute unless the percentage moved


def forecast(samples: list[tuple[float, float, float]], pct: float, resets_at: float, now: float,
             window: str) -> tuple[str, int] | None:
    """Where a usage window is heading, from its readings `(when, pct, resets_at)`:

      ("eta", s)    at this rate it reaches 100 % in s seconds, before it resets
      ("lasts", 0)  at this rate it doesn't, or the rate is zero
      None          too early to tell

    The rate is the recent one (readings of this window within the look-back, at least
    `min_span` apart); with no such history, the average since the window began once it has run
    for a while."""
    length, lookback, min_span, min_elapsed = PACE[window]
    if pct >= 100:
        return ("eta", 0)
    mine = [s for s in samples if abs(s[2] - resets_at) < 600 and now - lookback <= s[0] <= now + 60]
    rate = None
    when = now
    if len(mine) >= 2 and mine[-1][0] - mine[0][0] >= min_span:
        rate = (mine[-1][1] - mine[0][1]) / (mine[-1][0] - mine[0][0])
        when = mine[-1][0]
        pct = mine[-1][1]
    else:
        elapsed = now - (resets_at - length)
        if elapsed >= min_elapsed and pct > 0:
            rate = pct / elapsed
    if rate is None:
        return None
    if rate <= 0:
        return ("lasts", 0)
    hits = when + (100.0 - pct) / rate
    if hits >= resets_at:
        return ("lasts", 0)
    return ("eta", max(0, int(hits - now)))



def _num(value: Any) -> float | None:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    try:
        value = float(value)
    except OverflowError:
        return None
    return value if math.isfinite(value) else None


def _window_ok(w: Any) -> bool:
    """A saved usage window the payload can use: finite pct and reset time."""
    return isinstance(w, dict) and _num(w.get("pct")) is not None and _num(w.get("resets_at")) is not None


def _pid_times(raw: Any, pids: list[int]) -> dict[str, int]:
    if not isinstance(raw, dict):
        return {}
    return {key: value for p in pids if isinstance(value := raw.get(key := str(p)), int)
            and not isinstance(value, bool) and 0 < value < 2**64}


def parse_event(raw: bytes) -> dict[str, Any] | None:
    """One spool file -> a clean event, or None. Re-checks every field the hook wrote."""
    if len(raw) > MAX_FILE_BYTES:
        return None
    try:
        obj = json.loads(raw.decode("utf-8"))
    except (ValueError, RecursionError):
        return None
    if not isinstance(obj, dict) or obj.get("v") != 1:
        return None
    ts, name = _num(obj.get("ts")), obj.get("event")
    if ts is None or not isinstance(name, str) or not (name in HOOK_EVENTS or name == STATUS_EVENT):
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
    if isinstance(obj.get("agent"), str):
        ev["agent"] = clip_utf8(obj["agent"], AGENT_MAX_BYTES) or None
    if isinstance(obj.get("notification_type"), str):
        ev["notification_type"] = obj["notification_type"][:32]
    if isinstance(obj.get("pids"), list):
        pids = [p for p in obj["pids"][:PIDS_MAX] if isinstance(p, int) and not isinstance(p, bool) and 0 < p < 2**31]
        if pids:
            ev["pids"] = pids
            ev["pid_times"] = _pid_times(obj.get("pid_times"), pids)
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
    def __init__(self, config: ClaudeConfig, clock: Callable[[], float] = time.time,
                 usage_source: Callable[[], UsageReading | None] | None = None,
                 focus: Any = None, tokens: TokenStats | None = None) -> None:
        self.config = config
        self.clock = clock      # wall clock: hook timestamps are wall-clock times
        self.sessions: dict[str, _Session] = {}
        self.usage: dict[str, dict[str, float]] | None = None   # the plan-wide windows
        self.usage_ts = 0.0
        # The per-model weekly limit, kept on its own: only omp reports it, and a newer Claude
        # Code status line (which has none) must not throw an older omp reading's away.
        self.model_usage: dict[str, Any] | None = None
        self.model_ts = 0.0
        self.last_event: float | None = None
        self._started = False
        self._last_sig: str | None = None
        self._last_sent = 0.0
        self._last_prune = float("-inf")
        self._alerts: list[tuple[str, str, float]] = []   # (session, state, when) that started needing you
        self._usage_alert = False                  # the current session just reached usage_alert_pct
        self._usage_alerted_for: float | None = None   # resets_at of the 5-hour window it did for
        # Plan usage from somewhere other than Claude Code's status line (omp_usage.read_usage).
        # It can take seconds, so it runs in its own thread; the newest reading of either wins.
        self.usage_source = usage_source
        self._source_result: UsageReading | None = None     # written by the worker, under _source_lock
        self._source_lock = threading.Lock()
        self._source_thread: threading.Thread | None = None
        self._source_next = float("-inf")
        # Which terminal window a session is in (window_focus): for "Show on PC" and for noticing
        # that you are already looking at it. Swappable in tests.
        self.focus = focus if focus is not None else window_focus
        # Token totals from Claude Code's transcripts (config.toml `token_stats`).
        self.tokens = tokens
        self._hist: dict[str, list[tuple[float, float, float]]] = {}   # usage readings, for the pace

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
        """Makes the spool directory (owner-only) so the hooks start writing, and picks up the
        sessions and usage the companion knew before it restarted."""
        self._started = True
        spool = self.spool
        refuse_link(spool)
        spool.mkdir(parents=True, exist_ok=True, mode=0o700)
        refuse_link(spool)
        if os.name == "posix" and stat.S_IMODE(spool.stat().st_mode) & 0o077:
            spool.chmod(0o700)
        self._load_state()

    # ---- kept between restarts --------------------------------------------
    # A Claude Code session waiting for you sends nothing, so one the companion forgot when it
    # restarted would stay off the board until its next prompt.
    def _load_state(self) -> None:
        path = self.config.state
        if path is None or not path.is_file():
            return
        try:
            refuse_link(path)
            raw = json.loads(path.read_text(encoding="utf-8"))
            for row in raw.get("sessions", []):
                if not isinstance(row, dict):
                    continue
                s = _Session(**{k: row.get(k) for k in _Session.__dataclass_fields__})
                if (isinstance(s.id, str) and session_id8(s.id) == s.id and s.state in (*RANK, None)
                        and _num(s.since) is not None and _num(s.last) is not None
                        and all(v is None or isinstance(v, str) for v in (s.project, s.detail, s.agent))
                        and (s.pids is None or (isinstance(s.pids, list) and len(s.pids) <= PIDS_MAX and all(
                            isinstance(p, int) and not isinstance(p, bool) and 0 < p < 2**31 for p in s.pids)))
                        and (s.acked is None or _num(s.acked) is not None)):
                    s.pid_times = _pid_times(s.pid_times, s.pids or [])
                    self.sessions.setdefault(s.id, s)
            usage, ts = raw.get("usage"), _num(raw.get("usage_ts"))
            if isinstance(usage, dict) and ts is not None and ts > self.usage_ts:
                usage = {k: {"pct": w["pct"], "resets_at": w["resets_at"]}
                         for k, w in usage.items() if k in WINDOWS and _window_ok(w)}
                if usage:
                    self.usage, self.usage_ts = usage, float(ts)
            model, mts = raw.get("model_usage"), _num(raw.get("model_ts"))
            if (_window_ok(model) and isinstance(model.get("label"), str) and mts is not None
                    and mts > self.model_ts):
                self.model_usage = {k: model[k] for k in ("pct", "resets_at", "label")}
                self.model_ts = mts
            self._usage_alerted_for = _num(raw.get("usage_alerted_for"))
        except (OSError, ValueError, TypeError, AttributeError, RecursionError) as e:
            log.debug("ignoring the saved claude state: %s", type(e).__name__)

    def _save_state(self) -> None:
        path = self.config.state
        if path is None:
            return
        data = {"sessions": [vars(s) for s in self.sessions.values()],
                "usage": self.usage, "usage_ts": self.usage_ts,
                "model_usage": self.model_usage, "model_ts": self.model_ts,
                "usage_alerted_for": self._usage_alerted_for}
        try:
            safe_atomic_write_text(path, json.dumps(data, allow_nan=False))
        except (OSError, ValueError) as e:
            log.debug("couldn't save the claude state: %s", type(e).__name__)

    # ---- spool ----------------------------------------------------------
    def drain(self, now: float, delete: bool = True) -> int:
        """Reads (and deletes) up to MAX_PER_TICK spool files, oldest first, and
        applies them. Returns how many events were applied."""
        spool = self.spool
        try:
            refuse_link(spool)
            with os.scandir(spool) as entries:
                names = sorted(e.name for e in islice(entries, MAX_SPOOL_SCAN)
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
            if is_link(st) or not stat.S_ISREG(st.st_mode) or st.st_size > MAX_FILE_BYTES:
                return None
            flags = (os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
                     | getattr(os, "O_NONBLOCK", 0))
            fd = os.open(path, flags)
            try:
                if not stat.S_ISREG(os.fstat(fd).st_mode):
                    return None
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
            limits = ev.get("rate_limits") or {}
            plan = {k: v for k, v in limits.items() if k != MODEL_WINDOW}
            if plan and ts >= self.usage_ts:
                self._check_usage_alert(plan)
                self._note_history(plan, ts)
                self.usage, self.usage_ts = plan, ts
            if limits.get(MODEL_WINDOW) and ts >= self.model_ts:
                self.model_usage, self.model_ts = limits[MODEL_WINDOW], ts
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
        if ev.get("agent"):
            s.agent = ev["agent"]
        if ev.get("pids"):
            s.pids = ev["pids"]
            s.pid_times = ev.get("pid_times")
        s.last = max(s.last, ts)

        def enter(state: str, detail: str | None = None) -> None:
            if s.state != state:
                s.state, s.since, s.detail = state, ts, None
                if state in self.config.flash_on:
                    self._alerts.append((sid, state, ts))   # it starts needing you: see take_alerts()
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
            # A session waiting for you can sit untouched for hours (Claude Code sends nothing
            # meanwhile); anything else that falls silent that long has ended without saying so.
            max_age = IDLE_MAX_AGE_S if s.state == "input" else MAX_AGE_S
            if now - s.last > max_age or (s.state == "done" and now - s.since > DONE_TTL_S):
                del self.sessions[sid]

    # ---- payload ---------------------------------------------------------
    def payload(self, now: float) -> dict[str, Any]:
        """The `claude` message's data, per PROTOCOL.md."""
        shown = [(self._shown_state(s), s) for s in self.sessions.values() if s.state in RANK]
        # Most urgent state first; waiting ones longest-waiting first, the others newest first.
        shown.sort(key=lambda t: (RANK[t[0]], t[1].since if RANK[t[0]] <= RANK["input"] else -t[1].since, t[1].id))
        sessions = []
        for state, s in shown[:MAX_SESSIONS]:
            row: dict[str, Any] = {"id": s.id, "agent": s.agent or DEFAULT_AGENT}
            if s.project:
                row["project"] = s.project
            row["state"] = state
            if state == "permission" and s.detail:
                row["detail"] = s.detail
            row["age_s"] = max(0, int(now - s.since))
            if self._can_show(s):
                row["can_show"] = True       # "Show on PC" can find its window
            sessions.append(row)
        data: dict[str, Any] = {}
        usage: dict[str, Any] = {}
        for window in WINDOWS:
            w = (self.usage or {}).get(window)
            if w and w["resets_at"] > now:
                usage[window] = {"pct": int(round(w["pct"])), "resets_in_s": int(w["resets_at"] - now)}
                self._add_pace(usage[window], window, w, now)
        plan_known = bool(usage)
        m = self.model_usage
        if m and m["resets_at"] > now and m.get("label"):
            usage[MODEL_WINDOW] = {"label": m["label"], "pct": int(round(m["pct"])),
                                   "resets_in_s": int(m["resets_at"] - now)}
        if usage:
            usage["age_s"] = max(0, int(now - (self.usage_ts if plan_known else self.model_ts)))
            data["usage"] = usage
        data["sessions"] = sessions
        if self.tokens is not None and (tokens := self.tokens.snapshot(now)):
            data["tokens"] = tokens
        return data

    # ---- pace ------------------------------------------------------------------
    def _note_history(self, plan: dict[str, Any], ts: float) -> None:
        """Keeps the plan windows' readings (a minute apart, or when the percentage moves)."""
        for window, w in plan.items():
            if window not in PACE or not _window_ok(w):
                continue
            hist = self._hist.setdefault(window, [])
            if hist and ts - hist[-1][0] < HISTORY_EVERY_S and abs(hist[-1][1] - w["pct"]) < 0.05:
                continue
            hist.append((ts, float(w["pct"]), float(w["resets_at"])))
            del hist[:-HISTORY_MAX]

    def _add_pace(self, entry: dict[str, Any], window: str, w: dict[str, float], now: float) -> None:
        """`eta_s` / `lasts` for a plan window, when the reading is fresh enough to say."""
        if window not in PACE or now - self.usage_ts > PACE_STALE_S:
            return
        got = forecast(self._hist.get(window, []), w["pct"], w["resets_at"], now, window)
        if got is None:
            return
        if got[0] == "eta":
            entry["eta_s"] = got[1]
        else:
            entry["lasts"] = True

    # ---- the terminal window ------------------------------------------------------
    def _focused(self, s: _Session, fg: int | None) -> bool:
        return bool(fg is not None and s.pids and fg in s.pids and (
            self.focus is not window_focus or window_focus.matches_process(fg, s.pid_times or {})))

    def _can_show(self, s: _Session) -> bool:
        return bool(s.pids and self.focus.available() and (self.focus is not window_focus or s.pid_times))

    def _check_focus(self) -> None:
        """A session whose terminal is in front has been seen: what it waits with is
        acknowledged (an alert still to come is dropped, a finished turn stops being news)."""
        if not self.focus.available():
            return
        fg = self.focus.foreground_pid()
        if fg is None:
            return
        for s in self.sessions.values():
            if self._focused(s, fg):
                s.acked = s.since

    def _shown_state(self, s: _Session) -> str:
        """What the board is told: a finished turn (`input`) whose terminal was in front is
        `done`, so the Home tile and Standby stop calling for you. Permission requests and
        questions stay until they are answered."""
        return "done" if s.state == "input" and s.acked == s.since else s.state

    def show(self, sid: str) -> None:
        """"Show on PC": brings the session's terminal window to the front. Blocking. Raises
        ActionError("unknown id") for a session this tracker doesn't know, ("not supported")
        without a known terminal or off Windows, and what window_focus.show raises."""
        s = self.sessions.get(sid) if isinstance(sid, str) else None
        if s is None:
            raise ActionError("unknown id")
        if not self._can_show(s):
            raise ActionError("not supported")
        if self.focus is window_focus:
            self.focus.show(s.pids, s.pid_times)
        else:
            self.focus.show(s.pids)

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
        self._poll_usage_source(now)
        self.expire(now)
        self._check_focus()
        if self.tokens is not None:
            self.tokens.update(now)
        data = self.payload(now)
        sig = self._signature(data)
        if sig == self._last_sig and now - self._last_sent < RESEND_S:
            return None
        self._last_sig, self._last_sent = sig, now
        self._save_state()   # something changed: a restart picks up from here
        return data

    def take_alerts(self, now: float | None = None) -> list[tuple[str, str]]:
        """(session, state) for each session that started needing you (a state in `flash_on`)
        in the last ALERT_FRESH_S, since the last call. A permission request or a question is
        here at once; a finished turn (`input`) after `done_delay_s`, and only if the session is
        still in that state. Not here: a session whose terminal is in front (you are looking at
        it), a state sent again (omp's heartbeat) or restored after a restart (isn't new), one
        replayed from the spool after the companion was down (a question answered long ago)."""
        now = self.clock() if now is None else now
        fg = self.focus.foreground_pid() if self.focus.available() else None
        ready, waiting = [], []
        for sid, state, ts in self._alerts:
            s = self.sessions.get(sid)
            if s is None or s.state != state or s.since != ts:
                continue                       # gone, answered, or on to something else
            if s.acked == ts or self._focused(s, fg):
                continue
            delay = 0.0 if state in WAITING else self.config.done_delay_s
            due = ts + delay
            if delay and now < due:
                waiting.append((sid, state, ts))
            elif now - due <= ALERT_FRESH_S:
                ready.append((sid, state))
        self._alerts = waiting
        return ready

    def take_usage_alert(self) -> bool:
        """True once when the current session (5-hour window) reached `usage_alert_pct`."""
        hit, self._usage_alert = self._usage_alert, False
        return hit

    def _check_usage_alert(self, plan: dict[str, Any]) -> None:
        """Did the 5-hour window reach the line? Once per window (by its reset time), whatever
        readings come after, even across companion restarts (kept in the state file)."""
        limit = self.config.usage_alert_pct
        new = plan.get("five_hour")
        if not limit or not isinstance(new, dict) or (_num(new.get("pct")) or 0) < limit:
            return
        reset = _num(new.get("resets_at")) or 0.0
        if self._usage_alerted_for is not None and abs(self._usage_alerted_for - reset) < 600:
            return
        self._usage_alerted_for, self._usage_alert = reset, True

    def _poll_usage_source(self, now: float) -> None:
        """Applies the last reading of the extra usage source, and asks it again when due."""
        if self.usage_source is None:
            return
        with self._source_lock:
            got, self._source_result = self._source_result, None
        if got is not None:
            ts, limits = got
            self.apply({"ts": ts, "event": STATUS_EVENT, "rate_limits": limits})
        busy = self._source_thread is not None and self._source_thread.is_alive()
        if now >= self._source_next and not busy:
            self._source_next = now + USAGE_SOURCE_PERIOD_S
            self._source_thread = threading.Thread(target=self._read_source, name="usage-source", daemon=True)
            self._source_thread.start()

    def _read_source(self) -> None:
        try:
            result = self.usage_source() if self.usage_source else None
            with self._source_lock:
                self._source_result = result
        except Exception as e:      # a broken source must not stop the tracker
            log.debug("usage source failed: %s", type(e).__name__)

    def resend(self) -> None:
        """A new connection: the next update() sends whatever the state is."""
        self._last_sig = None

    def doctor(self) -> dict[str, Any]:
        """For `bureau doctor`: a look at the spool without consuming it."""
        now = self.clock()
        spool = self.spool
        info: dict[str, Any] = {"spool": str(spool), "spool exists": spool.is_dir()}
        if self.usage_source is not None:
            try:
                reading = self.usage_source()
            except Exception:
                reading = None
            names = {"five_hour": "5-hour", "seven_day": "weekly"}
            info["plan usage from omp"] = (", ".join(f"{names[k]} {round(v['pct'])} % used"
                                                     for k, v in reading[1].items() if k in names)
                                           if reading else "none (is omp signed in to a Claude plan?)")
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
