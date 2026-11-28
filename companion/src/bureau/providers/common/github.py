"""GitHub for the board's GitHub tab: contribution chart, open work, CI status.

Uses a personal access token (classic or fine-grained, read-only is enough).
Everything is about "the person the token belongs to", so no username is needed.

The parsing functions take plain data and do no I/O, so tests can feed them samples.
"""

from __future__ import annotations

import json
import logging
import re
import time
import urllib.parse
import urllib.request
from dataclasses import dataclass, field
from typing import Any, Callable

log = logging.getLogger(__name__)

API = "https://api.github.com"
WEEKS = 20          # columns in the board's chart
MAX_REPOS = 4       # CI rows on the board
STALE_S = 60 * 60   # a part that fails keeps its last good value this long
MAX_BYTES = 4 * 2**20
_REPO = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")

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

    Raises ValueError when the reply has no calendar (a 200 with an `errors` body:
    rate limit, SAML): unknown must not turn into zeros.
    """
    viewer = ((data or {}).get("data") or {}).get("viewer") if isinstance(data, dict) else None
    if not isinstance(viewer, dict):
        errors = data.get("errors") if isinstance(data, dict) else None
        first = errors[0] if isinstance(errors, list) and errors and isinstance(errors[0], dict) else {}
        raise ValueError("GitHub sent no contributions" + (f" ({str(first.get('message', ''))[:80]})" if first else ""))
    cal = (viewer.get("contributionsCollection") or {}).get("contributionCalendar")
    if not isinstance(cal, dict) or "totalContributions" not in cal:
        raise ValueError("GitHub sent no contribution calendar")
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


def _total_count(data: Any) -> int:
    """A search reply's total_count; ValueError when it has none (never 0 for unknown)."""
    n = data.get("total_count") if isinstance(data, dict) else None
    if isinstance(n, bool) or not isinstance(n, int) or n < 0:
        raise ValueError("GitHub search sent no total_count")
    return n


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
    def __init__(self, config: GithubConfig, clock: Callable[[], float] = time.monotonic) -> None:
        self.config = config
        self.clock = clock
        self._cache: dict[str, tuple[Any, float]] = {}   # part -> (last good value, when)
        self.repos: list[str] = []
        for repo in config.repos:
            # "owner/name" only: anything else would send the token to some other API path.
            if _REPO.match(repo) and ".." not in repo:
                self.repos.append(repo)
            else:
                log.warning("github: ignoring repo %r (expected owner/name)", repo)
        self.repos = self.repos[:MAX_REPOS]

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
            raw = resp.read(MAX_BYTES + 1)
        if len(raw) > MAX_BYTES:
            raise ValueError("GitHub reply too large")
        return json.loads(raw)

    def _part(self, key: str, fetch: Callable[[], Any], what: str) -> Any:
        """fetch(), remembered; on failure the last good value while it is fresh, else None."""
        try:
            value = fetch()
        except Exception as e:  # network, bad token, rate limit: try again next time
            log.warning("GitHub %s failed: %s", what, e)
            cached = self._cache.get(key)
            if cached and self.clock() - cached[1] <= STALE_S:
                return cached[0]
            return None
        self._cache[key] = (value, self.clock())
        return value

    def read(self) -> dict[str, Any]:
        """Blocking (network). Returns the `github` payload; a part that fails is left out
        (once its last good value is more than an hour old)."""
        payload: dict[str, Any] = {}
        contrib = self._part("contrib", lambda: parse_contributions(self._call("/graphql", {"query": _QUERY})),
                             "contributions")
        if contrib:
            payload.update(contrib)
        counts: dict[str, int] = {}
        for key, query in SEARCHES.items():
            n = self._part("count:" + key, lambda q=query: _total_count(
                self._call("/search/issues?per_page=1&q=" + urllib.parse.quote(q))),
                f"search ({key})")
            if n is not None:
                counts[key] = n
        if counts:
            payload["counts"] = counts
        ci = []
        for repo in self.repos:
            status = self._part("ci:" + repo, lambda r=repo: parse_ci(self._call(f"/repos/{r}/actions/runs?per_page=1")),
                                f"CI status for {repo}")
            ci.append({"repo": repo.split("/")[-1], "status": status or "unknown"})
        if ci:
            payload["ci"] = ci
        return payload
