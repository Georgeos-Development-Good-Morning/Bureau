"""Records what the Python companion produces, for the Rust parity tests (companion-rs/tests/golden).

Run from companion/:   uv run --extra art python ../companion-rs/tools/golden/record.py [group ...]
Python is frozen, so this runs once per ported feed; the Rust tests never run it. Deleted with
companion/ in M4.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

OUT = Path(__file__).resolve().parents[2] / "tests" / "golden"


def write(name: str, data) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / name).write_text(json.dumps(data, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    print("wrote", name)


def record_stats() -> None:
    from bureau.providers.common import stats as S

    # cpu %, memory [total, available], disk [used, total], net [[sent, recv] before, [sent, recv] after, seconds]
    inputs = [
        {"cpu": 23.449, "mem": [34359738368, 19327352832], "disk": [442700000000, 1024209543168],
         "net": [[1000000, 5000000], [1150000, 5290000], 1.0]},
        {"cpu": 0.25, "mem": [8589934592, 8589934591], "disk": [0, 500000000000],
         "net": [[10, 10], [5, 5], 1.0]},                                   # counters went back: unknown
        {"cpu": 100.0, "mem": [17179869184, 0], "disk": [999999999999, 1000000000000],
         "net": [[0, 0], [125000, 250000], 2.0]},
        {"cpu": 0.35, "mem": [4294967296, 1048576], "disk": [536870912, 1073741824],
         "net": [[0, 0], [1, 1], 0.0]},                                     # no time passed: the 1 ms floor
        {"cpu": 12.05, "mem": [1073741824, 1073741823], "disk": [1610612736, 3221225472],
         "net": [[7, 9], [7, 9], 5.0]},
    ]
    cases = []
    for c in inputs:
        before, after, dt = c["net"]
        nets = [SimpleNamespace(bytes_sent=before[0], bytes_recv=before[1]),
                SimpleNamespace(bytes_sent=after[0], bytes_recv=after[1])]
        fake = SimpleNamespace(
            cpu_percent=mock.Mock(side_effect=[0.0, c["cpu"]]),
            virtual_memory=lambda c=c: SimpleNamespace(total=c["mem"][0], available=c["mem"][1]),
            disk_usage=lambda _p, c=c: SimpleNamespace(used=c["disk"][0], total=c["disk"][1], free=c["disk"][1] - c["disk"][0]),
            net_io_counters=mock.Mock(side_effect=nets),
        )
        with mock.patch.object(S, "psutil", fake), mock.patch.object(S.time, "monotonic", side_effect=[0.0, dt]):
            provider = S.PsutilStats()
            cases.append({"input": c, "expected": provider.read()})
    write("stats.json", cases)


GROUPS = {"stats": record_stats}

if __name__ == "__main__":
    for g in (sys.argv[1:] or GROUPS):
        GROUPS[g]()
