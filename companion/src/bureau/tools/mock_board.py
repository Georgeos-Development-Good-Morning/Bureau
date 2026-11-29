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
    for flag in ("can_seek", "can_volume"):
        if flag in data and not isinstance(data[flag], bool):
            problems.append(f"'{flag}' must be true or false")
    if data.get("can_seek") is True and not (data.get("title") and _count(data.get("duration_s"), 1)):
        problems.append("'can_seek' needs a track with a known 'duration_s'")
    if "volume" in data and not (isinstance(data["volume"], int) and not isinstance(data["volume"], bool)
                                 and 0 <= data["volume"] <= 100):
        problems.append(f"'volume' must be an integer 0-100, got {data['volume']!r}")
    if data.get("can_volume") is True and "volume" not in data:
        problems.append("'can_volume' sent without 'volume'")
    if "accent" in data:
        accent = data["accent"]
        if not isinstance(accent, str) or not ACCENT.match(accent):
            problems.append(f"'accent' must be \"#RRGGBB\", got {accent!r}")
        elif not data.get("title"):
            problems.append("'accent' sent without a track")
    return problems


SITE_STATES = ("up", "down", "error")


def check_uptime(data: dict) -> list[str]:
    """What's wrong with an `uptime` payload, per PROTOCOL.md (empty list: nothing)."""
    problems = []
    sites = data.get("sites")
    if not isinstance(sites, list):
        return ["'sites' must be a list"]
    if len(sites) > 6:
        problems.append(f"at most 6 sites, got {len(sites)}")
    for n, site in enumerate(sites):
        where = f"sites[{n}]"
        if not isinstance(site, dict) or not isinstance(site.get("name"), str):
            problems.append(f"{where} needs a 'name'")
            continue
        if not isinstance(site.get("up"), bool):
            problems.append(f"{where}.up must be true or false (older boards read only that)")
        state = site.get("state")
        if state is not None:
            if state not in SITE_STATES:
                problems.append(f"{where}.state unknown: {state!r}")
            elif site.get("up") is not (state == "up"):
                problems.append(f"{where}.up must be true exactly when state is 'up'")
    return problems


LIGHT_LINKS = ("searching", "unreachable")
COLOR = re.compile(r"#[0-9A-Fa-f]{6}")          # whole string: fullmatch
SCENE_ID = re.compile(r"[A-Za-z0-9_-]{1,7}")
LIGHT_SCENES = 8


def check_lights(data: dict) -> list[str]:
    """What's wrong with a `lights` payload, per PROTOCOL.md (empty list: nothing)."""
    lights = data.get("lights")
    if not isinstance(lights, list):
        return ["'lights' must be a list"]
    problems = []
    if len(lights) > 6:
        problems.append(f"at most 6 lights, got {len(lights)}")
    for n, light in enumerate(lights):
        where = f"lights[{n}]"
        if not isinstance(light, dict) or not isinstance(light.get("id"), str) or not light["id"]:
            problems.append(f"{where} needs an 'id'")
            continue
        if light.get("kind") == "scene":
            if any(k in light for k in ("on", "link", "can_on_off", "can_color", "color", "kelvin", "scenes", "via")):
                problems.append(f"{where} is a scene: no 'on', 'link', 'can_on_off', colour or scenes")
            continue
        on = light.get("on")
        if on is not None and not isinstance(on, bool):
            problems.append(f"{where}.on must be true, false or null")
        if "brightness" in light and not (_count(light["brightness"], 1, 100) and isinstance(light["brightness"], int)):
            problems.append(f"{where}.brightness must be an integer 1-100")
        if "can_on_off" in light and not isinstance(light["can_on_off"], bool):
            problems.append(f"{where}.can_on_off must be true or false")
        if "can_color" in light and not isinstance(light["can_color"], bool):
            problems.append(f"{where}.can_color must be true or false")
        if "via" in light and not isinstance(light["via"], str):
            problems.append(f"{where}.via must be a string (\"bluetooth\" is the one boards know)")
        if "color" in light and not (isinstance(light["color"], str) and COLOR.fullmatch(light["color"])):
            problems.append(f"{where}.color must be '#RRGGBB'")
        if "kelvin" in light and not (_count(light["kelvin"], 2000, 9000) and isinstance(light["kelvin"], int)):
            problems.append(f"{where}.kelvin must be an integer 2000-9000")
        if "color" in light and "kelvin" in light:
            problems.append(f"{where}: a light shows a colour or a white, not both")
        if "scenes" in light:
            scenes = light["scenes"]
            if not isinstance(scenes, list) or len(scenes) > LIGHT_SCENES:
                problems.append(f"{where}.scenes must be a list of at most {LIGHT_SCENES}")
            else:
                for k, s in enumerate(scenes):
                    if (not isinstance(s, dict) or not isinstance(s.get("id"), str) or not SCENE_ID.fullmatch(s["id"])
                            or not isinstance(s.get("name"), str) or not s["name"]):
                        problems.append(f"{where}.scenes[{k}] needs an 'id' (1-7 of A-Z a-z 0-9 - _) and a 'name'")
        if "link" in light:
            if light["link"] not in LIGHT_LINKS:
                problems.append(f"{where}.link unknown: {light['link']!r}")
            elif on is not None:
                problems.append(f"{where}.link goes with on: null (no state known)")
    return problems


ACTION_KINDS = ("shortcut", "light", "media")


def check_action_result(data: dict) -> list[str]:
    """What's wrong with an `action_result` payload, per PROTOCOL.md (empty list: nothing)."""
    problems = []
    if not isinstance(data.get("id"), str) or not data["id"]:
        problems.append("'id' must be the action id the board sent")
    if data.get("kind") not in ACTION_KINDS:
        problems.append(f"'kind' must be one of {ACTION_KINDS}, got {data.get('kind')!r}")
    if not isinstance(data.get("ok"), bool):
        problems.append("'ok' must be true or false")
    if "error" in data:
        err = data["error"]
        if not isinstance(err, str) or len(err.encode("utf-8")) > 40:
            problems.append("'error' must be a string of at most 40 bytes")
        if data.get("ok") is True:
            problems.append("'error' only goes with ok: false")
    return problems


CLAUDE_STATES = ("permission", "question", "input", "working", "done")   # most urgent first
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
            for window in ("five_hour", "seven_day", "seven_day_model"):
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
                if window == "seven_day_model" and (not isinstance(w.get("label"), str) or not w["label"]
                                                    or len(w["label"].encode("utf-8")) > 15):
                    problems.append("'usage.seven_day_model.label' must be a model name of 1-15 bytes")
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
        if "agent" in s and (not isinstance(s["agent"], str) or not s["agent"]
                             or len(s["agent"].encode("utf-8")) > 15):
            problems.append(f"{where}.agent must be a non-empty string of at most 15 bytes")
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
        problems.append("sessions must be most urgent first (permission, question, input, working, done)")
    return problems


def swatch(accent: str) -> str:
    """A coloured block for terminals that do 24-bit colour."""
    r, g, b = (int(accent[i:i + 2], 16) for i in (1, 3, 5))
    return f"\x1b[48;2;{r};{g};{b}m    \x1b[0m {accent}"


# What a board sends as `diag` (numbers from the simulator; a real board measures them).
SAMPLE_DIAG = {"firmware": "mock", "uptime_s": 3600,
               "heap": {"internal_free": 61234, "internal_min_free": 40112, "internal_largest": 30720,
                        "psram_free": 6815744, "psram_min_free": 6291456},
               "httpd_stack_free": 2100, "lv_objects": 1075, "rssi": -58, "reset_reason": "poweron"}


class MockBoard:
    def __init__(self, token: str, tap_every: float = 0, quiet: bool = False,
                 art_max: int | None = 352, diag: dict | None = None) -> None:
        self.token = token
        self.tap_every = tap_every
        self.quiet = quiet
        self.art_max = art_max            # advertised in `welcome`; None = an older board
        self.diag = diag                  # sent once right after `welcome`, when given
        self.ws = None                    # the companion's connection, for tests that send actions
        self.results: list[dict] = []     # `action_result` payloads received
        self.received: list[Message] = []
        self.binary: list[bytes] = []
        self.hello: Message | None = None
        self.problems: list[str] = []     # protocol violations seen (tests check this is empty)
        self.accent: str | None = None    # the Music tab's current tint; None = default
        self.computer = ""                # the connected companion's `companion.computer`
        self.last_rx = 0.0                # when it last sent anything (monotonic)
        self.turned_away: list[str] = []  # `busy` / `replaced` sent, in order

    # Pairing, as the firmware does it (pair.c): a code is "on screen" while pair_code is set,
    # works once, and five wrong codes burn it. A successful pairing replaces `token`.
    pair_code: str | None = None
    pair_fails: int = 0
    paired: list[str] = []

    async def _pair(self, ws, msg: Message) -> None:
        import secrets

        def error(code: str):
            return ws.send(Message("error", {"code": code}).encode())

        if msg.v != protocol.VERSION:
            await error("bad_version")
            return
        if self.pair_fails >= 5:
            await error("pair_locked")
            return
        if not self.pair_code:
            await error("pair_closed")
            return
        code = msg.data.get("code")
        if not isinstance(code, str) or not secrets.compare_digest(code.encode(), self.pair_code.encode()):
            self.pair_fails += 1
            if self.pair_fails >= 5:
                self.pair_code = None
            await error("pair_locked" if self.pair_fails >= 5 else "bad_code")
            self.log("pairing refused: wrong code")
            return
        self.pair_code = None                       # single use
        self.token = secrets.token_hex(32)
        name = (msg.data.get("companion") or {}).get("name", "computer")
        self.paired = [*self.paired, str(name)]
        self.log(f"paired with {name}")
        await ws.send(Message("paired", {"token": self.token, "board": {"name": "mock"}}).encode())

    def log(self, *a) -> None:
        if not self.quiet:
            print(time.strftime("%H:%M:%S"), *a, flush=True)

    async def handler(self, ws) -> None:
        try:
            first = protocol.decode(await ws.recv())
        except Exception as e:
            self.log("bad first message:", e)
            return
        if first.type == "pair":
            await self._pair(ws, first)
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

        # One companion at a time, as hub_server.c: newest wins, unless it offers to `yield`
        # while the one in place still talks (anything within 5 s). The replaced one is told.
        c = first.data.get("companion") or {}
        computer = c.get("computer") if isinstance(c.get("computer"), str) else ""
        old = self.ws
        if old is not None and first.data.get("yield") is True and time.monotonic() - self.last_rx < 5.0:
            busy = {"code": "busy", **({"by": self.computer} if self.computer else {})}
            await ws.send(Message("error", busy).encode())
            self.turned_away.append("busy")
            self.log(f"busy: {computer or '?'} waits for {self.computer or '?'}")
            return
        # Take the place before any await, as the firmware sets s_client before sending:
        # a second hello arriving meanwhile then sees this one, not the old one.
        old_computer = self.computer
        self.ws, self.computer, self.last_rx = ws, computer, time.monotonic()
        if old is not None:
            replaced = {"code": "replaced", **({"by": computer} if computer else {})}
            try:
                await old.send(Message("error", replaced).encode())
                await old.close()
            except websockets.ConnectionClosed:
                pass
            self.turned_away.append("replaced")
            self.log(f"replaced {old_computer or '?'} with {computer or '?'}")

        self.hello = first
        self.log(f"hello from {c.get('name')} {c.get('version')} on {c.get('os')}")
        self.log("capabilities:", ", ".join(first.data.get("capabilities", [])))
        welcome = {"firmware": "mock", "screen": {"w": 800, "h": 480}}
        if self.art_max is not None:
            welcome["art_max"] = self.art_max
        await ws.send(Message("welcome", welcome).encode())
        self.ws = ws
        if self.diag is not None:
            await ws.send(Message("diag", self.diag).encode())

        tapper = asyncio.create_task(self._tap(ws)) if self.tap_every else None
        try:
            async for raw in ws:
                if ws is not self.ws:        # replaced: the board no longer listens to it
                    break
                self.last_rx = time.monotonic()
                if isinstance(raw, bytes):   # a binary frame: album art
                    self.binary.append(raw)
                    self.log(f"binary  {len(raw)} bytes, starts {raw[:8].hex()}")
                    self._art(raw)
                    continue
                msg = protocol.decode(raw)
                self.received.append(msg)
                self.log(f"{msg.type:7s}", json.dumps(msg.data, ensure_ascii=False))
                if msg.type == "media":
                    self._media(msg.data)
                elif msg.type == "claude":
                    self._claude(msg.data)
                elif msg.type == "uptime":
                    self._check("uptime", check_uptime(msg.data))
                elif msg.type == "lights":
                    self._check("lights", check_lights(msg.data))
                elif msg.type == "action_result":
                    self.results.append(msg.data)
                    self._check("action_result", check_action_result(msg.data))
        except websockets.ConnectionClosed:
            pass
        finally:
            if tapper:
                tapper.cancel()
            if ws is self.ws:
                self.ws, self.computer = None, ""
            self.log("companion disconnected")

    def _check(self, what: str, problems: list[str]) -> None:
        for p in problems:
            self.log(f"PROTOCOL VIOLATION ({what}):", p)
        self.problems += problems

    def _art(self, raw: bytes) -> None:
        """Covers must fit what this board advertised (240 for boards without art_max)."""
        if len(raw) < 8 or raw[:2] != b"BA":
            return self._check("binary", ["binary frame without the BA header"])
        w, h = int.from_bytes(raw[4:6], "little"), int.from_bytes(raw[6:8], "little")
        limit = self.art_max if self.art_max is not None else 240
        problems = []
        if w > limit or h > limit:
            problems.append(f"cover {w}x{h} is bigger than this board takes ({limit})")
        if len(raw) != 8 + w * h * 2:
            problems.append(f"cover {w}x{h} with {len(raw) - 8} bytes of pixels")
        self._check("binary", problems)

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
    ap.add_argument("--art-max", type=int, default=352, help="art_max in welcome (0: leave it out, like old firmware)")
    ap.add_argument("--diag", action="store_true", help="send a sample `diag` after welcome")
    ap.add_argument("--pair-code", help="show this 6-digit pairing code (try `bureau pair --host localhost --port 8765`)")
    args = ap.parse_args()

    async def serve() -> None:
        board = MockBoard(args.token, args.tap_every, art_max=args.art_max or None,
                          diag=SAMPLE_DIAG if args.diag else None)
        board.pair_code = args.pair_code
        async with websockets.serve(board.handler, "0.0.0.0", args.port):
            print(f"mock board on ws://localhost:{args.port}/ws  (token: {args.token})")
            await asyncio.Future()

    try:
        asyncio.run(serve())
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
