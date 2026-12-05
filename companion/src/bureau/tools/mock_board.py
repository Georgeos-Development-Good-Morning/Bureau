"""A fake board for developing without hardware.

    uv run bureau-mock-board --token dev
    BUREAU_TOKEN=dev uv run bureau --host localhost --port 8765

It speaks the same protocol as the firmware: checks `hello`, replies
`welcome`, prints everything it receives, and can send fake taps.

Every message type the companion sends has a check here (`CHECKS`, one row per type), which
says what is wrong with a payload per PROTOCOL.md. The example messages in
`protocol/fixtures/` at the repo root pass these checks (tests/test_fixtures.py), and the
firmware's parsers and simulator read the same files, so the two halves agree on each shape.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import math
import re
import ssl
import time
from collections import deque
from pathlib import Path

import websockets

from bureau import protocol
from bureau.protocol import ID_MAX_BYTES, Message, board_can_send_id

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


def check_lyrics(data: dict) -> list[str]:
    """What's wrong with a `lyrics` payload: `line` (the line being sung, may be "") and `next`
    are strings, short enough for the board's two-line display."""
    problems = []
    if "line" not in data:
        problems.append("'line' is missing (send \"\" for an instrumental gap)")
    for key in ("line", "next"):
        if key in data:
            if not isinstance(data[key], str):
                problems.append(f"'{key}' must be a string")
            elif len(data[key].encode("utf-8")) > 150:
                problems.append(f"'{key}' is over 150 bytes")
    return problems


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
GROUP_MEMBERS = 8
ALL_ENTRIES = 16        # the board keeps this many of `all` and ignores the rest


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
        if not board_can_send_id(light["id"]):
            problems.append(f"{where}.id is one the board drops (over {ID_MAX_BYTES} bytes, or control characters)")
        if light.get("kind") == "scene":
            if any(k in light for k in ("on", "link", "can_on_off", "can_color", "color", "kelvin", "scenes", "via", "group")):
                problems.append(f"{where} is a scene: no 'on', 'link', 'can_on_off', colour, scenes or group")
            continue
        on = light.get("on")
        if on is not None and not isinstance(on, bool):
            problems.append(f"{where}.on must be true, false or null")
        if "brightness" in light and not (_count(light["brightness"], 0, 100) and isinstance(light["brightness"], int)):
            problems.append(f"{where}.brightness must be an integer 0-100")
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
        if "group" in light:
            problems += _check_group(where, light)
    problems += _check_all(data)
    if isinstance(data.get("all"), list):
        problems += _check_lights_against_all(lights, data["all"])
    return problems


def _check_lights_against_all(lights: list, entries: list) -> list[str]:
    """`lights` holds the shown entries of `all`, group marks agreeing. (An entry the board
    would drop is already flagged on its own, so it is not flagged again here.)"""
    problems = []
    by_id: dict = {}
    for e in entries:
        if isinstance(e, dict) and isinstance(e.get("id"), str):
            if e["id"] in by_id:
                problems.append(f"'all' lists {e['id']!r} twice")
            by_id.setdefault(e["id"], e)
    for n, light in enumerate(lights):
        if not isinstance(light, dict) or not isinstance(light.get("id"), str):
            continue
        e = by_id.get(light["id"])
        if e is None or e.get("hidden") is not False:
            problems.append(f"lights[{n}] is shown, so 'all' must list it with hidden: false")
        elif ("group" in light) != (e.get("group") is True):
            problems.append(f"lights[{n}] and 'all' disagree on whether {light['id']!r} is a group")
    return problems


def _check_group(where: str, light: dict) -> list[str]:
    group = light["group"]
    if not isinstance(group, dict):
        return [f"{where}.group must be an object"]
    n = {k: group.get(k) for k in ("count", "on", "missing")}
    if not all(isinstance(v, int) and not isinstance(v, bool) for v in n.values()):
        return [f"{where}.group needs integer 'count', 'on' and 'missing'"]
    problems = []
    if not 1 <= n["count"] <= GROUP_MEMBERS:
        problems.append(f"{where}.group.count must be 1-{GROUP_MEMBERS}")
    for key in ("on", "missing"):
        if not 0 <= n[key] <= n["count"]:
            problems.append(f"{where}.group.{key} must be 0 to count")
    if "scenes" in light or "via" in light:
        problems.append(f"{where} is a group: no scenes or via")
    if light.get("kind") != "light":
        problems.append(f"{where} is a group: its kind is 'light'")
    if not problems:
        # What the board's settle rule relies on: on needs count - missing members on, off needs none.
        count, gon, missing, on = n["count"], n["on"], n["missing"], light.get("on")
        if gon + missing > count:
            problems.append(f"{where}.group: on + missing is more than count")
        if missing == count and not (on is None and "link" in light):
            problems.append(f"{where}: no member answers, so 'on' is null with a 'link'")
        if on is True and gon == 0:
            problems.append(f"{where}: on is true but group.on is 0")
        if on is False and gon != 0:
            problems.append(f"{where}: on is false but group.on is not 0")
    return problems


def _check_all(data: dict) -> list[str]:
    """`all`: every entry, shown or hidden. A companion sends at most 16 (the board would keep the
    first 16 and ignore the rest, and skip an entry whose id it can't send back), so more than that,
    or such an id, is the companion's mistake here, as it is for `lights`."""
    if "all" not in data:
        return []
    entries = data["all"]
    if not isinstance(entries, list):
        return ["'all' must be a list"]
    problems = []
    if len(entries) > ALL_ENTRIES:
        problems.append(f"at most {ALL_ENTRIES} entries in 'all', got {len(entries)} (the board ignores the rest)")
    for n, e in enumerate(entries):
        where = f"all[{n}]"
        if not isinstance(e, dict) or not isinstance(e.get("id"), str) or not e["id"]:
            problems.append(f"{where} needs an 'id'")
            continue
        if not board_can_send_id(e["id"]):
            problems.append(f"{where}.id is one the board drops (over {ID_MAX_BYTES} bytes, or control characters)")
        if not isinstance(e.get("name"), str):
            problems.append(f"{where}.name must be a string")
        for key in ("hidden", "group"):
            if not isinstance(e.get(key), bool):
                problems.append(f"{where}.{key} must be true or false")
    return problems


ACTION_KINDS = ("shortcut", "light", "media", "agent", "github")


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


def check_tokens(tokens) -> list[str]:
    """What's wrong with a `claude` message's `tokens` (empty list: nothing, or absent)."""
    if tokens is None:
        return []
    if not isinstance(tokens, dict):
        return ["'tokens' must be an object"]
    problems = []
    days = tokens.get("days")
    if not isinstance(days, list) or len(days) != 7 or not all(_whole(n, 0) for n in days):
        problems.append("'tokens.days' must be 7 counts, oldest first, today last")
    models = tokens.get("models", [])
    if not isinstance(models, list) or len(models) > 3:
        problems.append("'tokens.models' must be a list of at most 3")
    else:
        for n, m in enumerate(models):
            if (not isinstance(m, dict) or not isinstance(m.get("name"), str) or not m["name"]
                    or len(m["name"].encode("utf-8")) > 15 or not _whole(m.get("tokens"), 0)):
                problems.append(f"tokens.models[{n}] needs a name of 1-15 bytes and a token count")
    return problems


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
                if "eta_s" in w and (not _count(w["eta_s"]) or w.get("lasts") is not None):
                    problems.append(f"'usage.{window}.eta_s' must be >= 0 and not go with 'lasts'")
                if "lasts" in w and w["lasts"] is not True:
                    problems.append(f"'usage.{window}.lasts' is only ever true")
                if ("eta_s" in w or "lasts" in w) and window == "seven_day_model":
                    problems.append("'usage.seven_day_model' has no pace forecast")
                if window == "seven_day_model" and (not isinstance(w.get("label"), str) or not w["label"]
                                                    or len(w["label"].encode("utf-8")) > 15):
                    problems.append("'usage.seven_day_model.label' must be a model name of 1-15 bytes")
            if "age_s" in usage and not _count(usage["age_s"]):
                problems.append(f"'usage.age_s' must be >= 0, got {usage['age_s']!r}")
    problems += check_tokens(data.get("tokens"))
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
        if "can_show" in s and s["can_show"] is not True:
            problems.append(f"{where}.can_show is only ever true")
    if ranks != sorted(ranks):
        problems.append("sessions must be most urgent first (permission, question, input, working, done)")
    return problems


def _number(value) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def _whole(value, low: int | None = None, high: int | None = None) -> bool:
    return (isinstance(value, int) and not isinstance(value, bool)
            and (low is None or value >= low) and (high is None or value <= high))


# `stats`: each section's values, and the range a known one must be in (None: unknown, always fine).
STATS_SECTIONS = {
    "cpu": {"load": (0, 100), "temp": (-100, 1000)},
    "ram": {"used_mb": (0, None), "total_mb": (0, None)},
    "gpu": {"load": (0, 100), "temp": (-100, 1000), "vram_used_mb": (0, None), "vram_total_mb": (0, None)},
    "disk": {"used_gb": (0, None), "total_gb": (0, None)},
    "net": {"up_kbps": (0, None), "down_kbps": (0, None)},
}


def check_stats(data: dict) -> list[str]:
    """What's wrong with a `stats` payload, per PROTOCOL.md (empty list: nothing)."""
    problems = []
    for name, fields in STATS_SECTIONS.items():
        section = data.get(name)
        if section is None:
            continue            # not in this computer's capabilities, or unknown as a whole
        if not isinstance(section, dict):
            problems.append(f"'{name}' must be an object or null")
            continue
        for key, (low, high) in fields.items():
            value = section.get(key)
            if value is None:
                continue        # unknown: null, never 0
            if not _number(value) or value < low or (high is not None and value > high):
                problems.append(f"'{name}.{key}' must be a number in range or null, got {value!r}")
    return problems


LINE_STATES = ("normal", "alert", "unknown")


def check_transit(data: dict) -> list[str]:
    """What's wrong with a `transit` payload, per PROTOCOL.md (empty list: nothing)."""
    problems = []
    lines = data.get("lines", [])
    if not isinstance(lines, list):
        problems.append("'lines' must be a list")
        lines = []
    for n, line in enumerate(lines):
        where = f"lines[{n}]"
        if not isinstance(line, dict) or not isinstance(line.get("id"), str) or not line["id"]:
            problems.append(f"{where} needs an 'id'")
            continue
        if line.get("status") not in LINE_STATES:
            problems.append(f"{where}.status unknown: {line.get('status')!r}")
        if "text" in line and not isinstance(line["text"], str):
            problems.append(f"{where}.text must be a string")
    deps = data.get("departures", [])
    if not isinstance(deps, list):
        return problems + ["'departures' must be a list"]
    if len(deps) > 6:
        problems.append(f"at most 6 departures, got {len(deps)}")
    for n, dep in enumerate(deps):
        where = f"departures[{n}]"
        if not isinstance(dep, dict) or not isinstance(dep.get("route"), str) or not dep["route"]:
            problems.append(f"{where} needs a 'route'")
            continue
        if "label" in dep and not isinstance(dep["label"], str):
            problems.append(f"{where}.label must be a string")
        minutes = dep.get("minutes", [])
        if not isinstance(minutes, list) or len(minutes) > 3 or not all(_whole(m) for m in minutes):
            problems.append(f"{where}.minutes must be up to 3 whole minutes")
        elif minutes != sorted(minutes):
            problems.append(f"{where}.minutes must be soonest first")
    return problems


WEEK = re.compile(r"[0-4]{0,7}")                # one digit per day; the current week is shorter
CI_STATES = ("success", "failure", "running", "unknown")


REPO_ID = re.compile(r"[A-Za-z0-9_-]{1,7}")
PR_ID = re.compile(r"[A-Za-z0-9_:-]{1,15}")
REVIEWS = ("approved", "changes", "review", "draft", "none")
TRIAGE_KEYS = ("needs_triage", "ready_for_agent", "ready_for_human", "needs_info")


def _text(value, max_bytes: int) -> bool:
    return isinstance(value, str) and len(value.encode("utf-8")) <= max_bytes


def check_github_repos(data: dict) -> list[str]:
    """What's wrong with the `repos` and `minutes` of a `github` payload (PROTOCOL.md)."""
    problems = []
    repos = data.get("repos", [])
    if not isinstance(repos, list) or len(repos) > 6:
        problems.append("'repos' must be a list of at most 6")
        repos = []
    for n, r in enumerate(repos):
        where = f"repos[{n}]"
        if not isinstance(r, dict):
            problems.append(f"{where} must be an object")
            continue
        if not isinstance(r.get("id"), str) or not REPO_ID.fullmatch(r["id"]):
            problems.append(f"{where}.id must be 1-7 letters, digits, - or _")
        if not _text(r.get("name"), 31) or not r.get("name"):
            problems.append(f"{where}.name must be text of at most 31 bytes")
        for key in ("prs_need_you", "issues_for_you", "last_commit_age_s"):
            if key in r and not _whole(r[key], 0, 10**9):
                problems.append(f"{where}.{key} must be a whole number 0 to 10^9, got {r[key]!r}")
        if "release" in r and not _text(r["release"], 15):
            problems.append(f"{where}.release must be text of at most 15 bytes")
        ci = r.get("ci")
        if ci is not None:
            if not isinstance(ci, dict):
                problems.append(f"{where}.ci must be an object")
            else:
                for key in ("main", "branch"):
                    if key in ci and ci[key] not in CI_STATES:
                        problems.append(f"{where}.ci.{key} unknown: {ci[key]!r}")
                if "branch_name" in ci and not _text(ci["branch_name"], 23):
                    problems.append(f"{where}.ci.branch_name must be text of at most 23 bytes")
                if "age_s" in ci and not _whole(ci["age_s"], 0, 10**9):
                    problems.append(f"{where}.ci.age_s must be a whole number 0 to 10^9")
        prs = r.get("prs", [])
        if not isinstance(prs, list) or len(prs) > 3:
            problems.append(f"{where}.prs must be a list of at most 3")
            prs = []
        for k, p in enumerate(prs):
            at = f"{where}.prs[{k}]"
            if not isinstance(p, dict):
                problems.append(f"{at} must be an object")
                continue
            if not isinstance(p.get("id"), str) or not PR_ID.fullmatch(p["id"]):
                problems.append(f"{at}.id must be 1-15 letters, digits, :, - or _")
            if "title" in p and not _text(p["title"], 47):
                problems.append(f"{at}.title must be text of at most 47 bytes")
            if "number" in p and not _whole(p["number"], 0):
                problems.append(f"{at}.number must be a whole number >= 0")
            if "ci" in p and p["ci"] not in CI_STATES:
                problems.append(f"{at}.ci unknown: {p['ci']!r}")
            if "review" in p and p["review"] not in REVIEWS:
                problems.append(f"{at}.review unknown: {p['review']!r}")
            if "age_s" in p and not _whole(p["age_s"], 0, 10**9):
                problems.append(f"{at}.age_s must be a whole number 0 to 10^9")
        labels = r.get("labels")
        if labels is not None:
            if not isinstance(labels, dict):
                problems.append(f"{where}.labels must be an object")
            else:
                for key in ("open", "assigned", *TRIAGE_KEYS):
                    if key in labels and not _whole(labels[key], 0, 10**9):
                        problems.append(f"{where}.labels.{key} must be a whole number 0 to 10^9")
                if "triage" in labels and not isinstance(labels["triage"], bool):
                    problems.append(f"{where}.labels.triage must be true or false")
        fw = r.get("firmware")
        if fw is not None and (not isinstance(fw, dict) or not _text(fw.get("latest"), 15)
                               or not _text(fw.get("board", ""), 15)):
            problems.append(f"{where}.firmware needs 'latest' (and optionally 'board') of at most 15 bytes")
    minutes = data.get("minutes")
    if minutes is not None:
        gh = minutes.get("github") if isinstance(minutes, dict) else None
        if not isinstance(gh, dict):
            problems.append("'minutes' must be an object with 'github'")
        else:
            for key in ("used", "included"):
                if key in gh and not _whole(gh[key], 0, 10**9):
                    problems.append(f"minutes.github.{key} must be a whole number 0 to 10^9, got {gh[key]!r}")
    return problems


def check_github(data: dict) -> list[str]:
    """What's wrong with a `github` payload, per PROTOCOL.md (empty list: nothing)."""
    problems = check_github_repos(data)
    if "user" in data and not isinstance(data["user"], str):
        problems.append("'user' must be a string")
    for key in ("total", "streak"):
        if key in data and not _whole(data[key], 0):
            problems.append(f"'{key}' must be a whole number >= 0, got {data[key]!r}")
    weeks = data.get("weeks", [])
    if not isinstance(weeks, list) or len(weeks) > 20:
        problems.append("'weeks' must be a list of at most 20")
    else:
        for n, week in enumerate(weeks):
            if not isinstance(week, str) or not WEEK.fullmatch(week):
                problems.append(f"weeks[{n}] must be up to 7 digits 0-4, got {week!r}")
    counts = data.get("counts")
    if counts is not None:
        if not isinstance(counts, dict):
            problems.append("'counts' must be an object")
        else:
            for key in ("prs", "reviews", "issues"):
                if counts.get(key) is not None and not _whole(counts[key], 0):
                    problems.append(f"'counts.{key}' must be a whole number >= 0 or null, got {counts[key]!r}")
    ci = data.get("ci", [])
    if not isinstance(ci, list) or len(ci) > 4:
        return problems + ["'ci' must be a list of at most 4"]
    for n, run in enumerate(ci):
        if not isinstance(run, dict) or not isinstance(run.get("repo"), str) or not run["repo"]:
            problems.append(f"ci[{n}] needs a 'repo'")
        elif run.get("status") not in CI_STATES:
            problems.append(f"ci[{n}].status unknown: {run.get('status')!r}")
    return problems


DATE = re.compile(r"\d{4}-\d{2}-\d{2}")


def check_countdowns(data: dict) -> list[str]:
    """What's wrong with a `countdowns` payload, per PROTOCOL.md (empty list: nothing)."""
    events = data.get("events")
    if not isinstance(events, list):
        return ["'events' must be a list"]
    problems = []
    if len(events) > 6:
        problems.append(f"at most 6 events, got {len(events)}")
    days = []
    for n, event in enumerate(events):
        where = f"events[{n}]"
        if not isinstance(event, dict) or not isinstance(event.get("title"), str) or not event["title"]:
            problems.append(f"{where} needs a 'title'")
            continue
        if not _whole(event.get("days"), 0):     # never negative: the board reads -1 as unknown
            problems.append(f"{where}.days must be whole days from today (0 or more), got {event.get('days')!r}")
        else:
            days.append(event["days"])
        if not isinstance(event.get("date"), str) or not DATE.fullmatch(event["date"]):
            problems.append(f"{where}.date must be 'YYYY-MM-DD', got {event.get('date')!r}")
    if days != sorted(days):
        problems.append("events must be soonest first")
    return problems


def check_config(data: dict) -> list[str]:
    """What's wrong with a `config` payload, per PROTOCOL.md (empty list: nothing)."""
    shortcuts = data.get("shortcuts", [])
    if not isinstance(shortcuts, list):
        return ["'shortcuts' must be a list"]
    problems = []
    for n, sc in enumerate(shortcuts):
        where = f"shortcuts[{n}]"
        sid = sc.get("id") if isinstance(sc, dict) else None
        if not isinstance(sid, str) or not sid:
            problems.append(f"{where} needs an 'id'")
            continue
        if not board_can_send_id(sid):
            problems.append(f"{where}.id is one the board can't send back (over {ID_MAX_BYTES} bytes, or control characters)")
        for key in ("label", "icon"):
            if key in sc and not isinstance(sc[key], str):
                problems.append(f"{where}.{key} must be a string")
    return problems


# One row per message type the companion sends once signed in: what is wrong with its payload.
CHECKS = {
    "stats": check_stats,
    "media": check_media,
    "lyrics": check_lyrics,
    "config": check_config,
    "transit": check_transit,
    "github": check_github,
    "lights": check_lights,
    "countdowns": check_countdowns,
    "uptime": check_uptime,
    "claude": check_claude,
    "action_result": check_action_result,
}


def swatch(accent: str) -> str:
    """A coloured block for terminals that do 24-bit colour."""
    r, g, b = (int(accent[i:i + 2], 16) for i in (1, 3, 5))
    return f"\x1b[48;2;{r};{g};{b}m    \x1b[0m {accent}"


# What a board sends as `diag` (numbers from the simulator; a real board measures them).
SAMPLE_DIAG = {"firmware": "mock", "uptime_s": 3600,
               "heap": {"internal_free": 61234, "internal_min_free": 40112, "internal_largest": 30720,
                        "psram_free": 6815744, "psram_min_free": 6291456},
               "httpd_stack_free": 2100, "lv_objects": 1075, "rssi": -58, "reset_reason": "poweron"}

# PROTOCOL.md, "Frame limits": what hub_session_frame_ok() lets through. Beyond them the board
# closes the connection without a word.
TEXT_MAX = 16 * 1024                # bytes in one text frame, once signed in
PREAUTH_MAX = 2048                  # any frame before a successful hello
ART_MAX_FRAME = 8 + 352 * 352 * 2   # the largest binary frame: a full-size cover


def frame_problem(raw: str | bytes, signed_in: bool) -> str | None:
    """Why the board would close the connection on this frame (None: it reads it)."""
    binary = isinstance(raw, bytes)
    size = len(raw) if binary else len(raw.encode("utf-8"))
    if not signed_in:
        if binary:
            return "binary frame before hello"
        return f"{size}-byte frame before hello (the board takes {PREAUTH_MAX})" if size > PREAUTH_MAX else None
    limit = ART_MAX_FRAME if binary else TEXT_MAX
    if size > limit:
        return f"{size}-byte {'binary' if binary else 'text'} frame (the board takes {limit})"
    return None


class MockBoard:
    def __init__(self, token: str, tap_every: float = 0, quiet: bool = False,
                 art_max: int | None = 352, diag: dict | None = None,
                 capture_limit: int | None = None) -> None:
        self.token = token
        self.tap_every = tap_every
        self.quiet = quiet
        self.art_max = art_max            # advertised in `welcome`; None = an older board
        self.diag = diag                  # sent once right after `welcome`, when given
        self.firmware = "mock"            # the firmware version `welcome` names (an install changes it)
        self.ws = None                    # the companion's connection, for tests that send actions
        self.results: list[dict] | deque[dict] = [] if capture_limit is None else deque(maxlen=capture_limit)
        self.received: list[Message] | deque[Message] = [] if capture_limit is None else deque(maxlen=capture_limit)
        self.binary: list[bytes] | deque[bytes] = [] if capture_limit is None else deque(maxlen=capture_limit)
        self.hello: Message | None = None
        self.problems: list[str] | deque[str] = [] if capture_limit is None else deque(maxlen=capture_limit)
        self.accent: str | None = None    # the Music tab's current tint; None = default
        self.computer = ""                # the connected companion's `companion.computer`
        self.last_rx = 0.0                # when it last sent anything (monotonic)
        self.turned_away: list[str] | deque[str] = [] if capture_limit is None else deque(maxlen=capture_limit)
        self.paired: list[str] | deque[str] = [] if capture_limit is None else deque(maxlen=capture_limit)

    # Pairing, as the firmware does it (pair.c): a code is "on screen" while pair_code is set,
    # works once, and five wrong codes burn it. A successful pairing replaces `token`.
    pair_code: str | None = None
    pair_fails: int = 0

    async def _pair(self, ws, msg: Message) -> None:
        import secrets

        def error(code: str):
            return ws.send(Message("error", {"code": code}).encode())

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
        self.paired.append(str(name))
        self.log(f"paired with {name}")
        await ws.send(Message("paired", {"token": self.token, "board": {"name": "mock"}}).encode())

    def log(self, *a) -> None:
        if not self.quiet:
            print(time.strftime("%H:%M:%S"), *a, flush=True)

    def _refuse(self, ws, problem: str) -> None:
        """The board drops the TCP connection: no `error`, no close frame."""
        self._check("frame", [problem])
        ws.transport.abort()

    async def handler(self, ws) -> None:
        try:
            raw = await ws.recv()
            while raw in ("", b""):           # empty frames are ignored
                raw = await ws.recv()
        except websockets.ConnectionClosed:
            return
        if (problem := frame_problem(raw, signed_in=False)) is not None:
            return self._refuse(ws, problem)
        try:
            first = protocol.decode(raw)
        except protocol.UnsupportedVersion:
            await ws.send(Message("error", {"code": "bad_version"}).encode())
            return
        except Exception as e:
            self.log("bad first message:", e)
            return
        if first.type == "pair":
            await self._pair(ws, first)
            return
        if first.type != "hello":
            await ws.send(Message("error", {"code": "hello_required"}).encode())
            return
        if first.data.get("token") != self.token:
            await ws.send(Message("error", {"code": "bad_token", "message": "token mismatch"}).encode())
            self.log("rejected: bad token")
            return

        # One companion at a time, as hub_session.c: newest wins, unless it offers to `yield`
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
        welcome = {"firmware": self.firmware, "screen": {"w": 800, "h": 480}}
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
                if (problem := frame_problem(raw, signed_in=True)) is not None:
                    self._refuse(ws, problem)
                    break
                if raw in ("", b""):         # empty frames are ignored
                    continue
                if isinstance(raw, bytes):   # a binary frame: album art
                    self.binary.append(raw)
                    self.log(f"binary  {len(raw)} bytes, starts {raw[:8].hex()}")
                    self._art(raw)
                    continue
                try:
                    msg = protocol.decode(raw)
                except protocol.ProtocolError as e:
                    self._check("message", [str(e)])
                    continue
                self.received.append(msg)
                self.log(f"{msg.type:7s}", json.dumps(msg.data, ensure_ascii=False))
                check = CHECKS.get(msg.type)    # an unknown type is ignored, as the board does
                if check is not None:
                    self._check(msg.type, check(msg.data))
                if msg.type == "media":
                    self._media(msg.data)
                elif msg.type == "claude":
                    self._claude(msg.data)
                elif msg.type == "action_result":
                    self.results.append(msg.data)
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
        if raw[2:4] != b"\x01\x01":   # the board ignores anything but kind 1 (album art), format 1 (RGB565)
            return self._check("binary", [f"binary frame of kind {raw[2]}, format {raw[3]}: the board ignores it"])
        w, h = int.from_bytes(raw[4:6], "little"), int.from_bytes(raw[6:8], "little")
        limit = self.art_max if self.art_max is not None else 240
        problems = []
        if w > limit or h > limit:
            problems.append(f"cover {w}x{h} is bigger than this board takes ({limit})")
        if len(raw) != 8 + w * h * 2:
            problems.append(f"cover {w}x{h} with {len(raw) - 8} bytes of pixels")
        self._check("binary", problems)

    def _media(self, data: dict) -> None:
        accent = data.get("accent")
        # Like the firmware: a valid accent tints the tab; absent or bad, back to the default.
        self.accent = accent if isinstance(accent, str) and ACCENT.match(accent) else None
        if self.accent:
            self.log("        accent", swatch(self.accent))

    def _claude(self, data: dict) -> None:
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


def make_identity(folder: Path, name: str = "board", hostname: str = "bureau") -> tuple[Path, Path]:
    """A throwaway TLS identity shaped like the board's own (firmware/main/tls_identity.c): an
    ECDSA P-256 key and a self-signed certificate naming <hostname>.local and tls.SERVER_NAME,
    CA:FALSE. Written to `folder` as <name>.crt / <name>.key.pem-like files; returns their paths.
    Needs the `cryptography` package (a dev dependency): for tests and `--tls` only."""
    import datetime

    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec
    from cryptography.x509.oid import NameOID

    from bureau import tls

    key = ec.generate_private_key(ec.SECP256R1())
    subject = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, hostname)])
    cert = (x509.CertificateBuilder()
            .subject_name(subject).issuer_name(subject)
            .public_key(key.public_key())
            .serial_number(x509.random_serial_number())
            .not_valid_before(datetime.datetime(2020, 1, 1, tzinfo=datetime.timezone.utc))
            .not_valid_after(datetime.datetime(2125, 12, 31, 23, 59, 59, tzinfo=datetime.timezone.utc))
            .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=False)
            .add_extension(x509.KeyUsage(digital_signature=True, content_commitment=False, key_encipherment=False,
                                         data_encipherment=False, key_agreement=False, key_cert_sign=False,
                                         crl_sign=False, encipher_only=False, decipher_only=False), critical=True)
            .add_extension(x509.SubjectAlternativeName([x509.DNSName(f"{hostname}.local"),
                                                        x509.DNSName(tls.SERVER_NAME)]), critical=False)
            .sign(key, hashes.SHA256()))
    folder.mkdir(parents=True, exist_ok=True)
    crt_path, key_path = folder / f"{name}.crt", folder / f"{name}.keyfile"
    crt_path.write_bytes(cert.public_bytes(serialization.Encoding.PEM))
    key_path.write_bytes(key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                           serialization.NoEncryption()))
    return crt_path, key_path


def server_context(crt_path: Path, key_path: Path) -> ssl.SSLContext:
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(crt_path, key_path)
    return ctx


# ---- firmware updates over HTTPS (ota.c, ota_ask.c) ------------------------------------------------
# The firmware serves these on the same TLS port as the WebSocket (esp_http_server). A websockets
# server can't read a request body, so the mock serves them on a port of their own.

ESP_IMAGE_MAGIC = 0xE9
DESC_OFFSET, DESC_END = 32, 32 + 256       # esp_app_desc_t follows the first segment header
OTA_SLOT_BYTES = 7 * 2**20                 # partitions.csv: two 7 MB slots
_OTA_VERSION = re.compile(r"[0-9A-Za-z.+_-]{1,31}")
_OTA_SHA256 = re.compile(r"[0-9a-f]{64}")


def _image_version(image: bytes) -> str:
    raw = image[DESC_OFFSET + 16:DESC_OFFSET + 48].split(b"\0", 1)[0]
    return raw.decode("ascii", "replace")


def _version_key(text: str) -> tuple[int, ...]:
    return tuple(int(n) for n in re.findall(r"\d+", text)[:3])


class MockOta:
    """The board's update endpoints, as firmware/main/ota.c and ota_ask.c answer them.

    The conversation (ota.py): `POST /update/request` opens a question and answers its id;
    `GET /update/status` (header `X-Bureau-Grant`) says where it stands; `POST /update` with that
    grant installs the image. What a person does on the board is scripted, not timed, so tests
    don't sleep: `answer` is what they tap ("allow", "deny", "timeout", or "never" for no answer)
    once `answer_after` status polls have been made.

    `confirm=False` is the board's "Confirm updates" setting off: no question, the image is taken.
    `legacy=True` is firmware from before the question: `/update/request` answers 404.
    `rollback=True` is a new firmware that can't get onto Wi-Fi: the board answers the upload
    "updated" and then comes back on the old one (the bootloader's rollback). `cooldown=True`
    answers 429 to a request made right after a refusal. Nothing real is written anywhere.
    """

    def __init__(self, board: "MockBoard", *, answer: str = "allow", answer_after: int = 0,
                 confirm: bool = True, legacy: bool = False, rollback: bool = False,
                 cooldown: bool = False, slot_bytes: int = OTA_SLOT_BYTES, wait_s: int = 60) -> None:
        self.board = board
        self.answer, self.answer_after = answer, answer_after
        self.confirm, self.legacy, self.rollback, self.cooldown = confirm, legacy, rollback, cooldown
        self.slot_bytes, self.wait_s = slot_bytes, wait_s
        self.requests: list[dict[str, str]] = []      # headers of each /update/request, lower-case names
        self.installed: list[dict[str, str]] = []     # {"version", "sha256"} of each image taken
        self.refused: list[str] = []                  # why each upload was refused
        self.paths: list[str] = []                    # "METHOD /path" of everything asked
        self._id: str | None = None
        self._state = "unknown"
        self._polls = 0
        self._spent = False
        self._refused_at_request = False
        self._asked: dict[str, str] = {}
        self._allow_downgrade = False

    # -- the question ---------------------------------------------------------------------
    def _settle(self) -> None:
        if self._state != "asking" or self._polls < self.answer_after:
            return
        self._state = {"allow": "allowed", "deny": "denied", "timeout": "timeout"}.get(self.answer, "asking")

    def _request(self, headers: dict[str, str]) -> tuple[int, str]:
        version, sha = headers.get("x-bureau-version"), headers.get("x-bureau-sha256")
        if version is not None and not _OTA_VERSION.fullmatch(version):
            return 400, "invalid X-Bureau-Version"
        if sha is not None and not _OTA_SHA256.fullmatch(sha):
            return 400, "invalid X-Bureau-Sha256"
        if self._state == "asking":
            return 409, "another update is waiting for an answer on the board"
        if self.cooldown and self._refused_at_request:
            return 429, "the board refused a moment ago; try again in a little while"
        self.requests.append(dict(headers))
        self._asked = {"version": version or "", "sha256": sha or ""}
        self._allow_downgrade = headers.get("x-bureau-force") == "1"
        self._id = "%016x" % (0x1234_5678_9ABC_DEF0 + len(self.requests))
        self._polls, self._spent = 0, False
        self._state = "allowed" if not self.confirm else "asking"
        if self._state == "asking":
            self._settle()
        self._refused_at_request = self._state in ("denied", "timeout")
        return 200, json.dumps({"id": self._id, "state": self._state, "wait_s": self.wait_s}) + "\n"

    def _status(self, headers: dict[str, str]) -> tuple[int, str]:
        if headers.get("x-bureau-grant") != self._id:
            return 200, json.dumps({"state": "unknown", "remaining_s": 0}) + "\n"
        self._polls += 1
        self._settle()
        self._refused_at_request = self._state in ("denied", "timeout")
        left = self.wait_s if self._state == "asking" else 0
        return 200, json.dumps({"state": self._state, "remaining_s": left}) + "\n"

    # -- the image --------------------------------------------------------------------------
    def _admit(self, headers: dict[str, str]) -> str | None:
        """None when the image may be taken, else why not (403)."""
        forced = headers.get("x-bureau-force") == "1"
        grant = headers.get("x-bureau-grant")
        if grant is not None:
            if grant != self._id or self._state != "allowed" or self._spent:
                return "not allowed on the board (ask again)"
            self._spent = True
            allow_downgrade = self._allow_downgrade
        elif self.confirm or forced:
            # A companion from before the question: the board asks on its own and holds the request.
            if self.answer != "allow":
                return {"deny": "refused on the board"}.get(self.answer, "nobody answered on the board")
            allow_downgrade, self._asked = forced, {"version": "", "sha256": ""}
        else:
            allow_downgrade = False
        if forced and not allow_downgrade:
            return "downgrade was not approved on the board"
        self._allow_downgrade = allow_downgrade
        return None

    def _install(self, headers: dict[str, str], image: bytes) -> tuple[int, str]:
        import hashlib

        if len(image) < DESC_END or len(image) > self.slot_bytes:
            return self._no(400, "wrong size for a firmware file")
        why = self._admit(headers)
        if why:
            return self._no(403, why)
        if image[0] != ESP_IMAGE_MAGIC:
            return self._no(400, "not a valid firmware image")
        theirs = _image_version(image)
        expected = self._asked.get("version", "")
        if expected and theirs != expected:
            return self._no(400, "firmware version differs from the approved version")
        if not self._allow_downgrade and _version_key(theirs) < _version_key(self.board.firmware):
            return self._no(400, "older than this firmware: request downgrade approval with bureau update --force")
        digest = hashlib.sha256(image).hexdigest()
        if self._asked.get("sha256") and digest != self._asked["sha256"]:
            return self._no(400, "firmware SHA-256 differs from the approved digest")
        self.installed.append({"version": theirs, "sha256": digest})
        if not self.rollback:
            self.board.firmware = theirs
        self._state = "unknown"
        return 200, "updated; the board is restarting\n"

    def _no(self, status: int, why: str) -> tuple[int, str]:
        self.refused.append(why)
        return status, why + "\n"

    # -- HTTP ---------------------------------------------------------------------------------
    def handle(self, method: str, path: str, headers: dict[str, str], body: bytes) -> tuple[int, str]:
        self.paths.append(f"{method} {path}")
        import secrets

        token = headers.get("x-bureau-token", "")
        if not secrets.compare_digest(token.encode(), self.board.token.encode()):
            return 401, "unauthorized\n"
        if (method, path) == ("POST", "/update/request") and not self.legacy:
            return self._request(headers)
        if (method, path) == ("GET", "/update/status") and not self.legacy:
            return self._status(headers)
        if (method, path) == ("POST", "/update"):
            return self._install(headers, body)
        return 404, "not found\n"

    def serve(self, host: str, port: int, ctx: ssl.SSLContext):
        """Starts the HTTPS server on a daemon thread; returns it (`.server_address`, `.shutdown()`)."""
        import threading
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

        mock = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args) -> None:
                pass

            def _go(self) -> None:
                length = int(self.headers.get("Content-Length") or 0)
                body = self.rfile.read(length) if 0 < length <= 16 * 2**20 else b""
                headers = {k.lower(): v for k, v in self.headers.items()}
                status, text = mock.handle(self.command, self.path, headers, body)
                data = text.encode()
                self.send_response(status)
                self.send_header("Content-Length", str(len(data)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(data)
                self.close_connection = True

            do_GET = do_POST = _go

        server = ThreadingHTTPServer((host, port), Handler)
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        server.daemon_threads = True
        threading.Thread(target=server.serve_forever, daemon=True).start()
        return server


def main() -> None:
    ap = argparse.ArgumentParser(description="Fake Bureau board for testing")
    ap.add_argument("--port", type=int, default=8765)
    bind = ap.add_mutually_exclusive_group()
    bind.add_argument("--host", default="127.0.0.1", help="address to listen on")
    bind.add_argument("--lan", action="store_const", const="0.0.0.0", dest="host", help="listen on all IPv4 interfaces")
    ap.add_argument("--token", default="dev")
    ap.add_argument("--tap-every", type=float, default=0, help="send a fake media tap every N seconds")
    ap.add_argument("--art-max", type=int, default=352, help="art_max in welcome (0: leave it out, like old firmware)")
    ap.add_argument("--diag", action="store_true", help="send a sample `diag` after welcome")
    ap.add_argument("--firmware", default="mock", help="the firmware version `welcome` names (an update changes it)")
    ap.add_argument("--pair-code", help="use this 6-digit pairing code (pass --plaintext to bureau pair when TLS is off)")
    ap.add_argument("--tls", action="store_true",
                    help="serve wss:// with a throwaway certificate like the board's (needs `cryptography`); "
                         "try `bureau pair --host localhost` with [board] tls_port set to --port")
    ap.add_argument("--tls-dir", type=Path,
                    help="with --tls: write the throwaway identity here (board.crt, board.keyfile) "
                         "instead of a new temporary folder, so a test can pin board.crt")
    ota = ap.add_argument_group("firmware updates (need --tls)")
    ota.add_argument("--ota-port", type=int, help="also serve the update endpoints (ota.c) over HTTPS on this port")
    ota.add_argument("--ota-answer", choices=("allow", "deny", "timeout", "never"), default="allow",
                     help="what is tapped on the 'Allow?' question (default allow)")
    ota.add_argument("--ota-answer-after", type=int, default=0, help="status polls before the answer arrives")
    ota.add_argument("--no-ota-confirm", action="store_true", help="the Confirm updates setting off: no question")
    ota.add_argument("--ota-legacy", action="store_true", help="firmware from before the question (404 to /update/request)")
    ota.add_argument("--ota-rollback", action="store_true", help="the new firmware can't join Wi-Fi: the board comes back on the old one")
    args = ap.parse_args()
    if args.ota_port and not args.tls:
        ap.error("--ota-port needs --tls (the board's updates are HTTPS only)")

    async def serve() -> None:
        board = MockBoard(args.token, args.tap_every, art_max=args.art_max or None,
                          diag=SAMPLE_DIAG if args.diag else None, capture_limit=500)
        board.pair_code = args.pair_code
        board.firmware = args.firmware
        ctx = None
        if args.tls:
            import tempfile

            from bureau import tls

            folder = args.tls_dir or Path(tempfile.mkdtemp(prefix="bureau-mock-tls-"))
            crt, key = make_identity(folder)
            ctx = server_context(crt, key)
            print(f"certificate fingerprint {tls.fingerprint(crt.read_text())}")
        if args.ota_port:
            updates = MockOta(board, answer=args.ota_answer, answer_after=args.ota_answer_after,
                              confirm=not args.no_ota_confirm, legacy=args.ota_legacy, rollback=args.ota_rollback)
            updates.serve(args.host, args.ota_port, ctx)
            print(f"update endpoints on https://{args.host}:{args.ota_port}")
        async with websockets.serve(board.handler, args.host, args.port, ssl=ctx):
            print(f"mock board on {'wss' if ctx else 'ws'}://{args.host}:{args.port}/ws")
            await asyncio.Future()

    try:
        asyncio.run(serve())
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
