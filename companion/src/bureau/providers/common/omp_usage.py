"""Claude plan usage read from omp (`omp usage --json`), for the board's Agents page.

omp signs in to Anthropic with the user's subscription and keeps the plan's 5-hour and
weekly windows (`api.anthropic.com/api/oauth/usage`). When omp is installed, the `claude`
tracker asks it every couple of minutes and feeds the two Claude windows into the Agents
page's usage, as Claude Code's status line does. Only the percentages and reset times are kept:
the report's account e-mail, organisation and ids are never stored, logged or sent.
"""

from __future__ import annotations

import json
import logging
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

from .claude import MODEL_WINDOW

log = logging.getLogger(__name__)


TIMEOUT_S = 30.0
MAX_OUTPUT_BYTES = 1 << 20
WINDOWS = {"5h": "five_hour", "7d": "seven_day"}   # omp window id -> the `claude` message's name
MODEL_LABEL_MAX_BYTES = 15                          # the board keeps 15 bytes (model_label[16])


def find_omp() -> str | None:
    """omp's executable from an absolute PATH directory (never the current directory)."""
    names = ("omp.exe", "omp.cmd") if sys.platform == "win32" else ("omp",)
    for d in os.environ.get("PATH", "").split(os.pathsep):
        d = d.strip().strip('"')
        if not d or not os.path.isabs(d):
            continue
        for name in names:
            p = Path(d) / name
            if p.is_file() and (sys.platform == "win32" or os.access(p, os.X_OK)):
                return str(p)
    return None


def _num(v: Any) -> float | None:
    if isinstance(v, bool) or not isinstance(v, (int, float)) or v != v or v in (float("inf"), float("-inf")):
        return None
    return float(v)


def parse_usage(data: Any) -> tuple[float, dict[str, dict[str, Any]]] | None:
    """`omp usage --json` -> (when it was read, {window: {pct, resets_at[, label]}}): the
    Anthropic report's plan-wide 5-hour ("five_hour") and 7-day ("seven_day") limits, and the
    first per-model 7-day limit ("seven_day_model", labelled with the model, e.g. "Fable"), as
    Claude's own usage screen lists them. None when there is no plan window."""
    if not isinstance(data, dict) or not isinstance(data.get("reports"), list):
        return None
    for report in data["reports"]:
        if not isinstance(report, dict) or report.get("provider") != "anthropic":
            continue
        fetched = _num(report.get("fetchedAt"))
        out: dict[str, dict[str, Any]] = {}
        for lim in report.get("limits") or []:
            if not isinstance(lim, dict):
                continue
            scope, window, amount = lim.get("scope") or {}, lim.get("window") or {}, lim.get("amount") or {}
            if not all(isinstance(x, dict) for x in (scope, window, amount)):
                continue
            tier = scope.get("tier")
            if tier:     # a limit on one model: only its weekly one is shown
                if window.get("id") != "7d" or not isinstance(tier, str):
                    continue
                name, label = MODEL_WINDOW, _label(tier)
            else:
                name, label = WINDOWS.get(window.get("id")), None
            if name is None or name in out or (name == MODEL_WINDOW and not label):
                continue
            used, fraction, resets = _num(amount.get("used")), _num(amount.get("usedFraction")), _num(window.get("resetsAt"))
            pct = used if amount.get("unit") == "percent" and used is not None else (
                fraction * 100 if fraction is not None else None)
            if pct is None or resets is None or resets <= 0:
                continue
            out[name] = {"pct": min(100.0, max(0.0, pct)), "resets_at": resets / 1000.0}
            if label:
                out[name]["label"] = label
        if (out.keys() & set(WINDOWS.values())) and fetched is not None and fetched > 0:
            return fetched / 1000.0, out
    return None


def _label(tier: str) -> str:
    """"fable" -> "Fable": printable, at most MODEL_LABEL_MAX_BYTES of UTF-8."""
    text = "".join(c for c in tier.replace("_", " ").replace("-", " ").title() if c.isprintable()).strip()
    return text.encode("utf-8")[:MODEL_LABEL_MAX_BYTES].decode("utf-8", "ignore").strip()


def read_usage(exe: str) -> tuple[float, dict[str, dict[str, Any]]] | None:
    """Runs `omp usage --json` (no shell, no window) and parses it. None on any failure."""
    try:
        done = subprocess.run([exe, "usage", "--json"], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, timeout=TIMEOUT_S,
                              creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    except (OSError, subprocess.SubprocessError) as e:
        log.debug("omp usage failed: %s", type(e).__name__)
        return None
    if done.returncode != 0 or len(done.stdout) > MAX_OUTPUT_BYTES:
        return None
    try:
        return parse_usage(json.loads(done.stdout.decode("utf-8", "replace")))
    except ValueError:
        return None
