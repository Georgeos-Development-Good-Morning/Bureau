"""Claude Code: plan usage and sessions waiting for you.

Claude Code tells the companion what it is doing through two of its own
features, both pointed at a small web server on 127.0.0.1 that only this
computer can reach:

- Hooks (`type: "http"` in ~/.claude/settings.json) POST each event to
  /hook. A `Notification` for a permission prompt, an idle prompt or a
  question marks that session as waiting; the session's next event (a
  prompt, a tool running, the turn ending) clears it.
- The status line command sends Claude Code's status JSON to /status, which
  carries `rate_limits`: how much of the 5-hour and weekly limits is used,
  and when each resets. The reply is the text Claude Code shows as its
  status line.

`bureau claude-setup` writes both into Claude Code's settings.
"""

from __future__ import annotations

import asyncio
import json
import logging
import os
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

log = logging.getLogger(__name__)

DEFAULT_PORT = 8766
MAX_WAITING = 5                 # rows on the board
MAX_BODY = 8 * 1024 * 1024      # a PostToolUse event carries the tool's output
FORGET_AFTER_S = 12 * 3600      # a session that vanished without saying so
HEADER = "X-Bureau"             # browsers can't add it without asking first (CORS)

# notification_type -> what the board says
REASONS = {
    "permission_prompt": "permission",
    "idle_prompt": "input",
    "agent_needs_input": "input",
    "elicitation_dialog": "question",
    "elicitation_url_dialog": "question",
}
# Any of these means the session is moving again.
CLEARS = {"UserPromptSubmit", "PreToolUse", "PostToolUse", "PostToolUseFailure",
          "Stop", "SessionEnd"}
HOOK_EVENTS = ("Notification", *sorted(CLEARS))


@dataclass
class ClaudeConfig:
    enabled: bool = False
    port: int = DEFAULT_PORT


@dataclass
class Waiting:
    project: str
    reason: str
    since: float


@dataclass
class Limit:
    pct: float
    resets_at: float | None     # Unix time


def _limit(raw: Any) -> Limit | None:
    if not isinstance(raw, dict):
        return None
    pct = raw.get("used_percentage")
    if not isinstance(pct, (int, float)):
        return None
    resets = raw.get("resets_at")
    if isinstance(resets, str):  # ISO date, just in case
        try:
            from datetime import datetime
            resets = datetime.fromisoformat(resets.replace("Z", "+00:00")).timestamp()
        except ValueError:
            resets = None
    return Limit(max(0.0, min(100.0, float(pct))),
                 float(resets) if isinstance(resets, (int, float)) else None)


def _limit_payload(limit: Limit | None, now: float) -> dict[str, Any] | None:
    if limit is None:
        return None
    if limit.resets_at is not None and now >= limit.resets_at:
        return {"pct": 0}       # the window has started over since Claude Code last said
    out: dict[str, Any] = {"pct": round(limit.pct)}
    if limit.resets_at is not None:
        out["resets_in_min"] = max(0, int((limit.resets_at - now) // 60))
    return out


class ClaudeCode:
    def __init__(self, cfg: ClaudeConfig) -> None:
        self.cfg = cfg
        self.waiting: dict[str, Waiting] = {}   # by session id
        self.session: Limit | None = None
        self.week: Limit | None = None
        self._server: asyncio.base_events.Server | None = None

    @property
    def capabilities(self) -> set[str]:
        return {"claude"} if self.cfg.enabled else set()

    # ---- what Claude Code sends ------------------------------------------------
    def on_hook(self, event: dict[str, Any], now: float | None = None) -> None:
        now = time.time() if now is None else now
        sid = str(event.get("session_id") or "")
        name = event.get("hook_event_name")
        if name == "Notification":
            reason = REASONS.get(str(event.get("notification_type") or ""))
            if reason:
                old = self.waiting.get(sid)
                cwd = str(event.get("cwd") or "")
                project = Path(cwd).name if cwd else "Claude Code"
                # Keep the first time it started waiting, so the board's minutes don't reset.
                self.waiting[sid] = Waiting(project, reason, old.since if old else now)
        elif name in CLEARS:
            self.waiting.pop(sid, None)

    def on_status(self, status: dict[str, Any]) -> str:
        """Remembers the usage, and returns the text for Claude Code's status line."""
        limits = status.get("rate_limits")
        if isinstance(limits, dict):
            self.session = _limit(limits.get("five_hour")) or self.session
            self.week = _limit(limits.get("seven_day")) or self.week
        parts = []
        model = status.get("model")
        if isinstance(model, dict) and model.get("display_name"):
            parts.append(str(model["display_name"]))
        ws = status.get("workspace")
        cwd = (ws.get("current_dir") if isinstance(ws, dict) else None) or status.get("cwd")
        if cwd:
            parts.append(Path(str(cwd)).name)
        now = time.time()
        for name, limit in (("session", self.session), ("week", self.week)):
            p = _limit_payload(limit, now)
            if p is not None:
                parts.append(f"{name} {p['pct']}%")
        return " · ".join(parts)

    # ---- what the board gets -----------------------------------------------------
    def payload(self, now: float | None = None) -> dict[str, Any]:
        now = time.time() if now is None else now
        for sid in [s for s, w in self.waiting.items() if now - w.since > FORGET_AFTER_S]:
            del self.waiting[sid]
        out: dict[str, Any] = {}
        if (s := _limit_payload(self.session, now)) is not None:
            out["session"] = s
        if (w := _limit_payload(self.week, now)) is not None:
            out["week"] = w
        oldest_first = sorted(self.waiting.values(), key=lambda w: w.since)[:MAX_WAITING]
        out["waiting"] = [{"project": w.project, "reason": w.reason,
                           "since_min": max(0, int((now - w.since) // 60))} for w in oldest_first]
        return out

    # ---- the little web server ---------------------------------------------------
    async def start(self) -> None:
        if self._server or not self.cfg.enabled:
            return
        try:
            self._server = await asyncio.start_server(self._client, "127.0.0.1", self.cfg.port)
            log.info("listening for Claude Code on 127.0.0.1:%d", self.cfg.port)
        except OSError as e:
            log.error("can't listen for Claude Code on port %d (%s); "
                      "is another companion running?", self.cfg.port, e)

    async def stop(self) -> None:
        if self._server:
            self._server.close()
            await self._server.wait_closed()
            self._server = None

    async def _client(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            status, body = await asyncio.wait_for(self._request(reader), 10)
        except (asyncio.TimeoutError, asyncio.IncompleteReadError, ConnectionError, ValueError):
            status, body = 400, b""
        reply = (f"HTTP/1.1 {status} {'OK' if status == 200 else 'Error'}\r\n"
                 f"Content-Type: text/plain; charset=utf-8\r\n"
                 f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n").encode() + body
        try:
            writer.write(reply)
            await writer.drain()
            writer.close()
        except ConnectionError:
            pass

    async def _request(self, reader: asyncio.StreamReader) -> tuple[int, bytes]:
        line = (await reader.readline()).decode("latin-1").split()
        headers: dict[str, str] = {}
        while (h := await reader.readline()) not in (b"\r\n", b"\n", b""):
            k, _, v = h.decode("latin-1").partition(":")
            headers[k.strip().lower()] = v.strip()
        if len(line) < 2 or line[0] != "POST":
            return 405, b""
        if HEADER.lower() not in headers:
            return 403, b""
        length = int(headers.get("content-length", "0"))
        if length < 0 or length > MAX_BODY:
            return 413, b""
        raw = await reader.readexactly(length)
        try:
            data = json.loads(raw)
        except (json.JSONDecodeError, UnicodeDecodeError):
            return 400, b""
        if not isinstance(data, dict):
            return 400, b""
        path = line[1].split("?")[0]
        if path == "/hook":
            self.on_hook(data)
            return 200, b""
        if path == "/status":
            return 200, self.on_status(data).encode()
        return 404, b""


# ---- setting up Claude Code -------------------------------------------------------
def settings_path() -> Path:
    base = os.environ.get("CLAUDE_CONFIG_DIR")
    return (Path(base) if base else Path.home() / ".claude") / "settings.json"


def _ours(hook: Any, port: int) -> bool:
    return isinstance(hook, dict) and str(hook.get("url", "")).startswith(f"http://127.0.0.1:{port}/")


def status_command(port: int) -> str:
    return (f'curl -s -m 1 -H "{HEADER}: 1" -H "Content-Type: application/json" '
            f"--data-binary @- http://127.0.0.1:{port}/status")


def install(settings: dict[str, Any], port: int = DEFAULT_PORT) -> tuple[dict[str, Any], bool]:
    """Adds Bureau's hooks and status line. Returns (settings, status_line_added).

    Leaves everything else alone, and doesn't add anything twice. A status line
    that is already there is kept (the caller tells the user what to add to it).
    """
    settings = remove(settings, port)
    hooks = settings.setdefault("hooks", {})
    entry = {"type": "http", "url": f"http://127.0.0.1:{port}/hook", "timeout": 2,
             "headers": {HEADER: "1"}}
    for event in HOOK_EVENTS:
        hooks.setdefault(event, []).append({"hooks": [dict(entry)]})
    added = "statusLine" not in settings
    if added:
        settings["statusLine"] = {"type": "command", "command": status_command(port)}
    return settings, added


def remove(settings: dict[str, Any], port: int = DEFAULT_PORT) -> dict[str, Any]:
    """Takes out what `install` added."""
    hooks = settings.get("hooks")
    if isinstance(hooks, dict):
        for event in list(hooks):
            groups = hooks[event]
            if not isinstance(groups, list):
                continue
            kept = []
            for g in groups:
                if isinstance(g, dict) and isinstance(g.get("hooks"), list):
                    g = {**g, "hooks": [h for h in g["hooks"] if not _ours(h, port)]}
                    if not g["hooks"]:
                        continue
                kept.append(g)
            if kept:
                hooks[event] = kept
            else:
                del hooks[event]
        if not hooks:
            del settings["hooks"]
    line = settings.get("statusLine")
    if isinstance(line, dict) and f"127.0.0.1:{port}/status" in str(line.get("command", "")):
        del settings["statusLine"]
    return settings


def is_installed(settings: dict[str, Any], port: int = DEFAULT_PORT) -> bool:
    hooks = settings.get("hooks")
    groups = hooks.get("Notification", []) if isinstance(hooks, dict) else []
    return any(_ours(h, port) for g in groups if isinstance(g, dict)
               for h in (g.get("hooks") or []))
