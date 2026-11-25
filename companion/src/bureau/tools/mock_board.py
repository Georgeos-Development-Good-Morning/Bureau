"""A fake board for developing without hardware.

    uv run bureau-mock-board --token dev
    BUREAU_TOKEN=dev uv run bureau --host localhost --port 8765

It speaks the same protocol as the firmware: checks `hello`, replies
`welcome`, prints everything it receives, and can send fake taps.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import re
import time

import websockets

from bureau import protocol
from bureau.protocol import Message

ACCENT = re.compile(r"^#[0-9A-Fa-f]{6}$")


def check_media(data: dict) -> list[str]:
    """What's wrong with a `media` payload, per PROTOCOL.md (empty list: nothing)."""
    problems = []
    if not isinstance(data.get("playing"), bool):
        problems.append("'playing' must be true or false")
    if "accent" in data:
        accent = data["accent"]
        if not isinstance(accent, str) or not ACCENT.match(accent):
            problems.append(f"'accent' must be \"#RRGGBB\", got {accent!r}")
        elif not data.get("title"):
            problems.append("'accent' sent without a track")
    return problems


CLAUDE_STATES = ("permission", "input", "working", "done")   # most urgent first
SESSION_ID = re.compile(r"^[0-9a-f]{8}$")


def _count(value, low: float = 0, high: float | None = None) -> bool:
    return (isinstance(value, (int, float)) and not isinstance(value, bool)
            and value >= low and (high is None or value <= high))


def check_claude(data: dict) -> list[str]:
    """What's wrong with a `claude` payload, per PROTOCOL.md (empty list: nothing)."""
    problems = []
    usage = data.get("usage")
    if usage is not None:
        if not isinstance(usage, dict):
            problems.append("'usage' must be an object or null")
        else:
            for window in ("five_hour", "seven_day"):
                w = usage.get(window)
                if w is None:
                    continue
                if not isinstance(w, dict):
                    problems.append(f"'usage.{window}' must be an object")
                    continue
                if "pct" in w and not _count(w["pct"], 0, 100):
                    problems.append(f"'usage.{window}.pct' must be 0-100, got {w['pct']!r}")
                if "resets_in_s" in w and not _count(w["resets_in_s"]):
                    problems.append(f"'usage.{window}.resets_in_s' must be >= 0, got {w['resets_in_s']!r}")
            if "age_s" in usage and not _count(usage["age_s"]):
                problems.append(f"'usage.age_s' must be >= 0, got {usage['age_s']!r}")
    sessions = data.get("sessions")
    if sessions is None:
        return problems
    if not isinstance(sessions, list):
        return problems + ["'sessions' must be a list"]
    if len(sessions) > 4:
        problems.append(f"at most 4 sessions, got {len(sessions)}")
    ranks = []
    for n, s in enumerate(sessions):
        where = f"sessions[{n}]"
        if not isinstance(s, dict):
            problems.append(f"{where} must be an object")
            continue
        if not isinstance(s.get("id"), str) or not SESSION_ID.match(s["id"]):
            problems.append(f"{where}.id must be 8 lower-case hex characters, got {s.get('id')!r}")
        if "project" in s and (not isinstance(s["project"], str)
                               or len(s["project"].encode("utf-8")) > 31):
            problems.append(f"{where}.project must be a string of at most 31 bytes")
        state = s.get("state")
        if state not in CLAUDE_STATES:
            problems.append(f"{where}.state unknown: {state!r}")
        else:
            ranks.append(CLAUDE_STATES.index(state))
        if "detail" in s and (not isinstance(s["detail"], str) or state != "permission"):
            problems.append(f"{where}.detail is only a tool name, for 'permission'")
        if "age_s" in s and not _count(s["age_s"]):
            problems.append(f"{where}.age_s must be >= 0, got {s['age_s']!r}")
    if ranks != sorted(ranks):
        problems.append("sessions must be most urgent first (permission, input, working, done)")
    return problems


def swatch(accent: str) -> str:
    """A coloured block for terminals that do 24-bit colour."""
    r, g, b = (int(accent[i:i + 2], 16) for i in (1, 3, 5))
    return f"\x1b[48;2;{r};{g};{b}m    \x1b[0m {accent}"


class MockBoard:
    def __init__(self, token: str, tap_every: float = 0, quiet: bool = False) -> None:
        self.token = token
        self.tap_every = tap_every
        self.quiet = quiet
        self.received: list[Message] = []
        self.binary: list[bytes] = []
        self.hello: Message | None = None
        self.problems: list[str] = []     # protocol violations seen (tests check this is empty)
        self.accent: str | None = None    # the Music tab's current tint; None = default

    def log(self, *a) -> None:
        if not self.quiet:
            print(time.strftime("%H:%M:%S"), *a, flush=True)

    async def handler(self, ws) -> None:
        try:
            first = protocol.decode(await ws.recv())
        except Exception as e:
            self.log("bad first message:", e)
            return
        if first.type != "hello":
            await ws.send(Message("error", {"code": "hello_required"}).encode())
            return
        if first.v != protocol.VERSION:
            await ws.send(Message("error", {"code": "bad_version"}).encode())
            return
        if first.data.get("token") != self.token:
            await ws.send(Message("error", {"code": "bad_token", "message": "token mismatch"}).encode())
            self.log("rejected: bad token")
            return

        self.hello = first
        c = first.data.get("companion", {})
        self.log(f"hello from {c.get('name')} {c.get('version')} on {c.get('os')}")
        self.log("capabilities:", ", ".join(first.data.get("capabilities", [])))
        await ws.send(Message("welcome", {"firmware": "mock", "screen": {"w": 800, "h": 480}}).encode())

        tapper = asyncio.create_task(self._tap(ws)) if self.tap_every else None
        try:
            async for raw in ws:
                if isinstance(raw, bytes):   # a binary frame: album art
                    self.binary.append(raw)
                    self.log(f"binary  {len(raw)} bytes, starts {raw[:8].hex()}")
                    continue
                msg = protocol.decode(raw)
                self.received.append(msg)
                self.log(f"{msg.type:7s}", json.dumps(msg.data, ensure_ascii=False))
                if msg.type == "media":
                    self._media(msg.data)
                elif msg.type == "claude":
                    self._claude(msg.data)
        except websockets.ConnectionClosed:
            pass
        finally:
            if tapper:
                tapper.cancel()
            self.log("companion disconnected")

    def _media(self, data: dict) -> None:
        problems = check_media(data)
        for p in problems:
            self.log("PROTOCOL VIOLATION (media):", p)
        self.problems += problems
        accent = data.get("accent")
        # Like the firmware: a valid accent tints the tab; absent or bad, back to the default.
        self.accent = accent if isinstance(accent, str) and ACCENT.match(accent) else None
        if self.accent:
            self.log("        accent", swatch(self.accent))

    def _claude(self, data: dict) -> None:
        problems = check_claude(data)
        for p in problems:
            self.log("PROTOCOL VIOLATION (claude):", p)
        self.problems += problems
        usage = data.get("usage") or {}
        parts = [f"{label} {usage[w]['pct']}%" for w, label in (("five_hour", "5h"), ("seven_day", "7d"))
                 if isinstance(usage.get(w), dict) and "pct" in usage[w]]
        self.log("        usage", " · ".join(parts) or "—")
        for s in data.get("sessions") or []:
            if isinstance(s, dict):
                detail = f" ({s['detail']})" if s.get("detail") else ""
                self.log(f"        {s.get('project', '—'):<20} {s.get('state')}{detail}, {s.get('age_s', '?')} s")

    async def _tap(self, ws) -> None:
        while True:
            await asyncio.sleep(self.tap_every)
            self.log("-> fake tap: media play_pause")
            await ws.send(Message("action", {"kind": "media", "id": "play_pause"}).encode())


def main() -> None:
    ap = argparse.ArgumentParser(description="Fake Bureau board for testing")
    ap.add_argument("--port", type=int, default=8765)
    ap.add_argument("--token", default="dev")
    ap.add_argument("--tap-every", type=float, default=0, help="send a fake media tap every N seconds")
    args = ap.parse_args()

    async def serve() -> None:
        board = MockBoard(args.token, args.tap_every)
        async with websockets.serve(board.handler, "0.0.0.0", args.port):
            print(f"mock board on ws://localhost:{args.port}/ws  (token: {args.token})")
            await asyncio.Future()

    try:
        asyncio.run(serve())
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
