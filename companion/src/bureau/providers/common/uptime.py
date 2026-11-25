"""Site uptime: is each website answering, and how fast.

A site is "up" when it answers with a normal page (HTTP 200-399, after
following redirects) within 10 seconds. Anything else, including an error
page, counts as down.
"""

from __future__ import annotations

import logging
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from typing import Any

from ...redact import redact_url

log = logging.getLogger(__name__)

MAX_SITES = 6      # rows on the board
TIMEOUT_S = 10


@dataclass
class Site:
    name: str
    url: str


def check(site: Site) -> dict[str, Any]:
    start = time.monotonic()
    up = False
    try:
        req = urllib.request.Request(site.url, headers={"User-Agent": "bureau-uptime"})
        with urllib.request.urlopen(req, timeout=TIMEOUT_S) as resp:
            resp.read(1)                      # wait for the first byte of the page
            up = 200 <= resp.status < 400
    except urllib.error.HTTPError as e:
        log.debug("%s answered %s", redact_url(site.url), e.code)
    except Exception as e:                    # DNS, refused, timeout, bad certificate
        log.debug("%s unreachable: %s", redact_url(site.url), type(e).__name__)
    return {"name": site.name, "up": up, "ms": int((time.monotonic() - start) * 1000)}


class Uptime:
    def __init__(self, sites: list[Site]) -> None:
        self.sites = sites[:MAX_SITES]

    @property
    def capabilities(self) -> set[str]:
        return {"uptime"} if self.sites else set()

    def read(self) -> dict[str, Any]:
        """Blocking (network). Checks every site at the same time."""
        with ThreadPoolExecutor(max_workers=MAX_SITES) as pool:
            return {"sites": list(pool.map(check, self.sites))}
