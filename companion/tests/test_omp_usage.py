"""Claude plan usage from `omp usage --json` on the Agents page."""

import json

from bureau.providers.common import omp_usage
from bureau.providers.common.claude import ClaudeConfig, ClaudeTracker
from bureau.tools.mock_board import check_claude

T0 = 1_800_000_000.0

# The shape of `omp usage --json` (2026-11-28), with the account fields it also carries.
REPORT = {
    "generatedAt": (T0 + 5) * 1000,
    "reports": [
        {"provider": "openai-codex", "fetchedAt": T0 * 1000, "limits": []},
        {
            "provider": "anthropic",
            "fetchedAt": (T0 - 30) * 1000,
            "limits": [
                {"id": "anthropic:5h", "scope": {"provider": "anthropic", "windowId": "5h", "shared": True},
                 "window": {"id": "5h", "resetsAt": (T0 + 7200) * 1000},
                 "amount": {"used": 28.000000000000004, "limit": 100, "usedFraction": 0.28, "unit": "percent"}},
                {"id": "anthropic:7d", "scope": {"provider": "anthropic", "windowId": "7d", "shared": True},
                 "window": {"id": "7d", "resetsAt": (T0 + 400000) * 1000},
                 "amount": {"used": 8, "limit": 100, "usedFraction": 0.08, "unit": "percent"}},
                {"id": "anthropic:7d:fable", "scope": {"provider": "anthropic", "windowId": "7d", "tier": "fable"},
                 "window": {"id": "7d", "resetsAt": (T0 + 400000) * 1000},
                 "amount": {"used": 0, "limit": 100, "usedFraction": 0, "unit": "percent"}},
            ],
            "metadata": {"email": "someone@example.com", "orgName": "Someone's Organization",
                         "accountId": "00000000", "subscriptionPlan": "Max 5x"},
        },
    ],
}


def test_the_plan_windows_are_read_and_nothing_about_the_account():
    ts, limits = omp_usage.parse_usage(REPORT)
    assert ts == T0 - 30
    assert limits == {"five_hour": {"pct": 28.000000000000004, "resets_at": T0 + 7200},
                      "seven_day": {"pct": 8.0, "resets_at": T0 + 400000},
                      # the per-model weekly limit, as Claude's usage screen lists it
                      "seven_day_model": {"pct": 0.0, "resets_at": T0 + 400000, "label": "Fable"}}
    assert "example.com" not in json.dumps(limits) and "Organization" not in json.dumps(limits)


def test_reports_without_claude_windows_give_nothing():
    for data in ({}, {"reports": []}, {"reports": [{"provider": "anthropic", "fetchedAt": T0 * 1000, "limits": []}]},
                 {"reports": [{"provider": "anthropic", "fetchedAt": T0 * 1000,
                               "limits": [{"window": {"id": "5h", "resetsAt": float("nan")},
                                           "scope": {}, "amount": {"used": 5, "unit": "percent"}}]}]}, "x", None):
        assert omp_usage.parse_usage(data) is None


def test_the_tracker_shows_omp_usage_and_the_newest_reading_wins(tmp_path):
    readings = [omp_usage.parse_usage(REPORT)]
    t = ClaudeTracker(ClaudeConfig(True, tmp_path / "spool"), clock=lambda: T0,
                      usage_source=lambda: readings[-1])
    t.update(T0)                       # asks the source (in its own thread)...
    t._source_thread.join(5)
    data = t.update(T0 + 1)            # ...and the next update shows it
    assert data["usage"]["five_hour"] == {"pct": 28, "resets_in_s": 7199, "lasts": True}
    assert data["usage"]["seven_day"]["pct"] == 8 and data["usage"]["age_s"] == 31
    assert data["usage"]["seven_day_model"] == {"label": "Fable", "pct": 0, "resets_in_s": 399999}
    assert check_claude(data) == []
    # A Claude Code status line read after it wins; an older omp reading doesn't undo that.
    t.apply({"ts": T0, "event": "StatusLine", "rate_limits": {"five_hour": {"pct": 40.0, "resets_at": T0 + 7000}}})
    t._poll_usage_source(T0 + 300)     # due again: asks the source, which still has the T0-30 reading
    t._source_thread.join(5)
    t._poll_usage_source(T0 + 301)
    usage = t.payload(T0 + 301)["usage"]
    assert usage["five_hour"]["pct"] == 40
    assert usage["seven_day_model"]["label"] == "Fable"   # Claude Code doesn't report it: omp's stays


def test_a_failing_source_leaves_the_tracker_working(tmp_path):
    def boom():
        raise RuntimeError("omp crashed")

    t = ClaudeTracker(ClaudeConfig(True, tmp_path / "spool"), clock=lambda: T0, usage_source=boom)
    t.update(T0)
    t._source_thread.join(5)
    t.update(T0 + 1)
    assert "usage" not in t.payload(T0 + 1)


def test_a_newer_claude_code_reading_keeps_omps_per_model_limit(tmp_path):
    # Claude Code's status line (no per-model limit) read after omp's report: its plan numbers
    # win, and omp's "Fable" limit still shows.
    t = ClaudeTracker(ClaudeConfig(True, tmp_path / "spool"), clock=lambda: T0)
    t.apply({"ts": T0, "event": "StatusLine", "rate_limits": {"five_hour": {"pct": 42.0, "resets_at": T0 + 7000}}})
    ts, limits = omp_usage.parse_usage(REPORT)            # read at T0 - 30
    t.apply({"ts": ts, "event": "StatusLine", "rate_limits": limits})
    usage = t.payload(T0 + 1)["usage"]
    assert usage["five_hour"]["pct"] == 42 and "seven_day" not in usage
    assert usage["seven_day_model"] == {"label": "Fable", "pct": 0, "resets_in_s": 399999}
