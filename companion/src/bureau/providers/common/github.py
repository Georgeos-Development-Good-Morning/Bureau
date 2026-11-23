"""GitHub for the board's GitHub tab: contribution chart, open work, CI status.

Uses a personal access token (classic or fine-grained, read-only is enough).
Everything is about "the person the token belongs to", so no username is needed.

The parsing functions take plain data and do no I/O, so tests can feed them samples.
"""

from __future__ import annotations

import json
import logging
import urllib.parse
import urllib.request
from dataclasses import dataclass, field
from typing import Any

log = logging.getLogger(__name__)

API = "https://api.github.com"
WEEKS = 20          # columns in the board's chart
MAX_REPOS = 4       # CI rows on the board

_LEVELS = {"NONE": 0, "FIRST_QUARTILE": 1, "SECOND_QUARTILE": 2, "THIRD_QUARTILE": 3,
           "FOURTH_QUARTILE": 4}

_QUERY = """
query {
  viewer {
    login
    contributionsCollection {
      contributionCalendar {
        totalContributions
        weeks { contributionDays { contributionCount contributionLevel } }
      }
    }
  }
}
"""

# What each count on the board searches for.
SEARCHES = {
    "prs": "is:open is:pr author:@me",
    "reviews": "is:open is:pr review-requested:@me",
    "issues": "is:open is:issue assignee:@me",
}


@dataclass
class GithubConfig:
    token: str = ""
    repos: list[str] = field(default_factory=list)  # "owner/name", for CI status


def parse_contributions(data: Any) -> dict[str, Any]:
    """GraphQL reply -> {"user", "total", "streak", "weeks"}.

    `weeks` is the last 20 weeks, oldest first, one string per week with a
    digit 0-4 per day (how dark the square is). The current week is shorter.
    """
    viewer = ((data or {}).get("data") or {}).get("viewer") or {}
    cal = (viewer.get("contributionsCollection") or {}).get("contributionCalendar") or {}
    days = [d for w in cal.get("weeks") or [] for d in w.get("contributionDays") or []]

    # Streak: days in a row with a contribution, ending today (or yesterday,
    # so the streak doesn't read 0 every morning before the first commit).
    counts = [int(d.get("contributionCount", 0)) for d in days]
    if counts and counts[-1] == 0:
        counts.pop()
    streak = 0
    for c in reversed(counts):
        if c == 0:
            break
        streak += 1

    weeks = ["".join(str(_LEVELS.get(d.get("contributionLevel"), 0)) for d in w.get("contributionDays") or [])
             for w in (cal.get("weeks") or [])[-WEEKS:]]
    return {
        "user": str(viewer.get("login", "")),
        "total": int(cal.get("totalContributions", 0)),
        "streak": streak,
        "weeks": weeks,
    }


def parse_ci(data: Any) -> str:
    """Latest workflow run of a repo -> success | failure | running | unknown."""
    runs = (data or {}).get("workflow_runs") or []
    if not runs:
        return "unknown"
    run = runs[0]
    if run.get("status") != "completed":
        return "running"  # queued, in_progress, waiting...
    conclusion = run.get("conclusion")
    if conclusion == "success":
        return "success"
    if conclusion in ("failure", "timed_out", "startup_failure"):
        return "failure"
    return "unknown"      # cancelled, skipped, neutral


class Github:
    def __init__(self, config: GithubConfig) -> None:
        self.config = config

    @property
    def capabilities(self) -> set[str]:
        return {"github"} if self.config.token else set()

    def _call(self, path: str, body: dict | None = None) -> Any:
        req = urllib.request.Request(
            API + path,
            data=json.dumps(body).encode() if body is not None else None,
            headers={
                "Authorization": f"Bearer {self.config.token}",
                "Accept": "application/vnd.github+json",
                "X-GitHub-Api-Version": "2022-11-28",
                "User-Agent": "bureau-companion",
            },
        )
        with urllib.request.urlopen(req, timeout=20) as resp:
            return json.load(resp)

    def read(self) -> dict[str, Any]:
        """Blocking (network). Returns the `github` payload; a part that fails is left out."""
        payload: dict[str, Any] = {}
        try:
            payload.update(parse_contributions(self._call("/graphql", {"query": _QUERY})))
        except Exception as e:  # network, bad token, rate limit: try again next time
            log.warning("GitHub contributions failed: %s", e)
        counts: dict[str, int] = {}
        for key, query in SEARCHES.items():
            try:
                found = self._call("/search/issues?per_page=1&q=" + urllib.parse.quote(query))
                counts[key] = int(found.get("total_count", 0))
            except Exception as e:
                log.warning("GitHub search (%s) failed: %s", key, e)
        if counts:
            payload["counts"] = counts
        ci = []
        for repo in self.config.repos[:MAX_REPOS]:
            try:
                status = parse_ci(self._call(f"/repos/{repo}/actions/runs?per_page=1"))
            except Exception as e:
                log.warning("GitHub CI status for %s failed: %s", repo, e)
                status = "unknown"
            ci.append({"repo": repo.split("/")[-1], "status": status})
        if ci:
            payload["ci"] = ci
        return payload
