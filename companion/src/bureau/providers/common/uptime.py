"""Site uptime: is each website answering, and how fast.

Each site gets a `state` (PROTOCOL.md, `uptime`):

- "up": it answered with a normal page (HTTP 200-399, after following redirects)
  within 10 seconds.
- "down": the site itself said no: an HTTP error status (400-599), the connection
  refused or reset, or a TLS handshake / certificate failure. Visitors would get an
  error too.
- "error": the check couldn't tell: the name didn't resolve (DNS), no answer within
  10 seconds (timeout), this computer's network is unreachable, or something else
  went wrong on our side. Shown as "Check failed", not as an outage.

`up` (true only for "up") is still sent for boards that don't know `state`.
"""

from __future__ import annotations

import errno
import http.client
import logging
import socket
import ssl
import time
import urllib.error
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from typing import Any

from ...redact import redact_url
from .net import http_message, open_http, read_http_chunk

log = logging.getLogger(__name__)

MAX_SITES = 6      # rows on the board
TIMEOUT_S = 10


@dataclass
class Site:
    name: str
    url: str


# Our side can't reach anything: the answer says nothing about the site.
_LOCAL_ERRNOS = {errno.ENETUNREACH, errno.ENETDOWN, errno.EHOSTUNREACH, errno.EADDRNOTAVAIL}


def classify(exc: BaseException) -> str:
    """"down" or "error" for an exception from urlopen (see the module docstring)."""
    if isinstance(exc, urllib.error.HTTPError):
        return "down"
    reason = exc.reason if isinstance(exc, urllib.error.URLError) else exc
    if isinstance(reason, (socket.gaierror, socket.herror)):
        return "error"                        # DNS
    if isinstance(reason, (TimeoutError, socket.timeout)):
        return "error"                        # no answer in time: can't say whose fault
    if isinstance(reason, ssl.SSLError):      # includes certificate failures
        return "down"
    if isinstance(reason, (ConnectionRefusedError, ConnectionResetError, ConnectionAbortedError)):
        return "down"
    if isinstance(reason, OSError) and reason.errno in _LOCAL_ERRNOS:
        return "error"
    if isinstance(reason, (http.client.HTTPException,)):
        return "down"                         # it answered, but not with HTTP that makes sense
    return "error"


def check(site: Site) -> dict[str, Any]:
    start = time.monotonic()
    state = "error"
    try:
        req = http_message(site.url, "GET", None, {"User-Agent": "bureau-uptime"})
        with open_http(req, TIMEOUT_S, allow_redirects=True) as (resp, deadline):
            read_http_chunk(resp, 1, deadline)  # wait for the first byte of the page
            state = "up" if 200 <= resp.status < 400 else "down"
    except urllib.error.HTTPError as e:
        log.debug("%s answered %s", redact_url(site.url), e.code)
        state = "down"
    except Exception as e:                    # DNS, refused, timeout, bad certificate
        state = classify(e)
        try:
            url = redact_url(site.url)
        except ValueError:
            url = "<bad url>"
        log.debug("%s unreachable (%s): %s", url, state, type(e).__name__)
    return {"name": site.name, "up": state == "up", "state": state,
            "ms": int((time.monotonic() - start) * 1000)}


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
