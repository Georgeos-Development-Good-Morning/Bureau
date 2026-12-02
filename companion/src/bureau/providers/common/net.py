"""Small helpers shared by the network integrations: bounded HTTP GETs and retry backoff."""

from __future__ import annotations

import time
import urllib.parse
import urllib.request
from typing import Callable

from ...redact import redact_url

USER_AGENT = "bureau-companion"
MAX_BYTES = 10 * 2**20       # nothing the companion fetches is legitimately bigger


class TooLarge(ValueError):
    pass


def http_get(url: str, headers: dict[str, str] | None = None, timeout: float = 20,
             max_bytes: int = MAX_BYTES) -> bytes:
    """GET with a socket timeout and a size cap. TLS is verified (urllib's default context).

    Only http and https: urllib also opens file: and other schemes, which no integration needs.
    webcal:// (calendar subscription links) is fetched as https://.
    """
    if url[:9].lower() == "webcal://":
        url = "https://" + url[9:]
    scheme = urllib.parse.urlsplit(url).scheme.lower()
    if scheme not in ("http", "https"):
        raise ValueError(f"only http and https are fetched, not {scheme or 'a URL with no scheme'!r}")
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT, **(headers or {})})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        body = resp.read(max_bytes + 1)
    if len(body) > max_bytes:
        raise TooLarge(f"reply from {redact_url(url)} is over {max_bytes // 2**20} MB")
    return body


def safe_error(e: BaseException, *urls: str) -> str:
    """An exception as text with any of `urls` (which may hold secrets) replaced by their host."""
    text = f"{type(e).__name__}: {e}"
    for u in urls:
        if u and u in text:
            text = text.replace(u, redact_url(u))
    return text


class Backoff:
    """When to try again: `period` after a success; after failures, `retry` doubling up to `cap`.

    Starts ready, so the first attempt happens straight away.
    """

    def __init__(self, period: float, retry: float, cap: float,
                 clock: Callable[[], float] = time.monotonic) -> None:
        self.period, self.retry, self.cap, self.clock = period, retry, cap, clock
        self.failures = 0
        self._next: float | None = None

    def ready(self) -> bool:
        return self._next is None or self.clock() >= self._next

    def success(self) -> None:
        self.failures = 0
        self._next = self.clock() + self.period

    def failure(self) -> float:
        self.failures += 1
        delay = min(self.retry * 2 ** (self.failures - 1), self.cap)
        self._next = self.clock() + delay
        return delay
