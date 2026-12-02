"""Bounded HTTP requests, atomic state files and retry backoff for integrations."""

from __future__ import annotations

import html
import http.client
import os
import socket
import stat
import string
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from contextlib import contextmanager
from pathlib import Path
from typing import Any, Callable

from ...redact import redact_url

USER_AGENT = "bureau-companion"
MAX_BYTES = 10 * 2**20       # nothing the companion fetches is legitimately bigger
_SENSITIVE = {"authorization", "govee-api-key", "apikey", "cookie", "x-bureau-token"}
_REDIRECT_CODES = {301, 302, 303, 307, 308}
_MAX_REDIRECTS = 5


class TooLarge(ValueError):
    pass


def _origin(url: str) -> tuple[str, str, int]:
    parts = urllib.parse.urlsplit(url)
    if parts.scheme not in ("http", "https") or not parts.hostname:
        raise ValueError("expected an HTTP or HTTPS URL with a hostname")
    port = parts.port
    return parts.scheme, parts.hostname, port if port is not None else (443 if parts.scheme == "https" else 80)


def _remaining(deadline: float) -> float:
    left = deadline - time.monotonic()
    if left <= 0:
        raise TimeoutError("HTTP deadline exceeded")
    return left


class _SafeRedirectHandler(urllib.request.HTTPRedirectHandler):
    def __init__(self, allow_redirects: bool, deadline: float) -> None:
        self.allow_redirects = allow_redirects
        self.deadline = deadline
        self.count = 0

    def http_response(self, req, fp):
        code = fp.code
        if not 300 <= code < 400:
            return fp
        headers = fp.headers
        location = headers.get("Location") or headers.get("URI")
        if self.allow_redirects and (code not in _REDIRECT_CODES or not location):
            return fp
        fp.close()     # urllib's default handler drains the intermediate body before closing it
        error = urllib.error.HTTPError(redact_url(req.full_url), code, "redirect refused", headers, None)
        if not self.allow_redirects or self.count >= _MAX_REDIRECTS:
            raise error
        try:
            if urllib.parse.urlsplit(location).scheme:
                _origin(location)   # reject malformed absolute URLs before resolving relative paths
            target = urllib.parse.urljoin(req.full_url, location)
            origin, destination = _origin(req.full_url), _origin(target)
        except ValueError:
            raise error from None
        sensitive = {k: v for k, v in req.header_items() if k.lower() in _SENSITIVE}
        if sensitive and origin[0] == "https" and destination[0] == "http":
            raise error
        target = urllib.parse.quote(target, safe=string.punctuation)
        try:
            redirect = self.redirect_request(req, fp, code, "redirect refused", headers, target)
        except urllib.error.HTTPError:
            raise error from None
        if redirect is None:
            raise error
        for key in sensitive:
            redirect.remove_header(key)
        if origin != destination:
            redirect.remove_header("Host")
        else:
            for key, value in sensitive.items():
                redirect.add_unredirected_header(key, value)
        self.count += 1
        return self.parent.open(redirect, timeout=_remaining(self.deadline))

    https_response = http_response


class _SocketDeadline:
    """Interrupt socket I/O if headers or chunk framing are sent one byte at a time."""

    def __init__(self, deadline: float) -> None:
        self.deadline = deadline
        self.sock: socket.socket | None = None
        self.lock = threading.Lock()

    def connection(self, base: type[http.client.HTTPConnection]):
        deadline = self

        class Connection(base):
            def connect(self):
                self.timeout = _remaining(deadline.deadline)
                super().connect()
                with deadline.lock:
                    deadline.sock = self.sock
                    _remaining(deadline.deadline)

        return Connection

    def expire(self) -> None:
        with self.lock:
            if self.sock is not None:
                try:
                    self.sock.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass


class _DeadlineHTTPHandler(urllib.request.HTTPHandler):
    def __init__(self, deadline: _SocketDeadline) -> None:
        super().__init__()
        self.connection = deadline.connection(http.client.HTTPConnection)

    def http_open(self, req):
        return self.do_open(self.connection, req)


class _DeadlineHTTPSHandler(urllib.request.HTTPSHandler):
    def __init__(self, deadline: _SocketDeadline) -> None:
        super().__init__()
        self.connection = deadline.connection(http.client.HTTPSConnection)

    def https_open(self, req):
        return self.do_open(self.connection, req)


def http_message(url: str, method: str, data: bytes | None,
                 headers: dict[str, str] | None) -> urllib.request.Request:
    _origin(url)
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("User-Agent", USER_AGENT)
    for key, value in (headers or {}).items():
        if key.lower() in _SENSITIVE:
            req.add_unredirected_header(key, value)
        else:
            req.add_header(key, value)
    return req


@contextmanager
def open_http(req: urllib.request.Request, timeout: float, allow_redirects: bool):
    """Open a verified HTTP response with a shared deadline for redirects and reads."""
    _origin(req.full_url)
    deadline = time.monotonic() + timeout
    sockets = _SocketDeadline(deadline)
    opener = urllib.request.build_opener(_SafeRedirectHandler(allow_redirects, deadline),
                                         _DeadlineHTTPHandler(sockets), _DeadlineHTTPSHandler(sockets))
    timer = threading.Timer(_remaining(deadline), sockets.expire)
    timer.daemon = True
    timer.start()
    try:
        with opener.open(req, timeout=_remaining(deadline)) as resp:
            _remaining(deadline)
            yield resp, deadline
    except urllib.error.HTTPError as e:
        e.close()
        raise
    except (OSError, http.client.HTTPException):
        _remaining(deadline)  # distinguish a timeout shutdown from other I/O errors
        raise
    finally:
        timer.cancel()


def read_http_chunk(resp: Any, size: int, deadline: float) -> bytes:
    left = _remaining(deadline)
    sock = getattr(getattr(getattr(resp, "fp", None), "raw", None), "_sock", None)
    if sock is not None:
        sock.settimeout(left)
    # read1 returns after one buffered/raw read, so slowly arriving bytes can't reset a
    # full socket timeout for each recv needed to fill a large read().
    result = getattr(resp, "read1", resp.read)(size)
    _remaining(deadline)
    return result


def read_http_body(resp: Any, deadline: float, max_bytes: int, url: str) -> bytes:
    body = bytearray()
    while len(body) <= max_bytes:
        chunk = read_http_chunk(resp, min(65536, max_bytes + 1 - len(body)), deadline)
        if not chunk:
            return bytes(body)
        body += chunk
    raise TooLarge(f"reply from {redact_url(url)} exceeds {max_bytes} bytes")


def http_request(url: str, *, method: str = "GET", data: bytes | None = None,
                 headers: dict[str, str] | None = None, timeout: float = 20,
                 max_bytes: int = MAX_BYTES, allow_redirects: bool = False) -> bytes:
    req = http_message(url, method, data, headers)
    with open_http(req, timeout, allow_redirects) as (resp, deadline):
        return read_http_body(resp, deadline, max_bytes, url)


def http_get(url: str, headers: dict[str, str] | None = None, timeout: float = 20,
             max_bytes: int = MAX_BYTES, *, allow_redirects: bool = True) -> bytes:
    return http_request(url, headers=headers, timeout=timeout, max_bytes=max_bytes,
                        allow_redirects=allow_redirects)


def is_link(info: os.stat_result) -> bool:
    """Also catch Windows junctions and other filesystem reparse points."""
    return stat.S_ISLNK(info.st_mode) or bool(
        getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)


def refuse_link(path: Path) -> None:
    try:
        info = path.lstat()
    except FileNotFoundError:
        return
    if is_link(info):
        raise OSError(f"refusing linked path: {path.name}")


def safe_atomic_write_text(path: Path, text: str, mode: int = 0o600) -> None:
    """Write a private, exclusively created sibling and replace the destination atomically."""
    refuse_link(path)
    fd, name = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".tmp", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="") as f:
            f.write(text)
            f.flush()
            if os.name == "posix":
                os.fchmod(f.fileno(), mode)
        refuse_link(path)
        os.replace(name, path)
    finally:
        Path(name).unlink(missing_ok=True)


def strip_html(text: str, max_len: int = 120) -> str:
    """Strip tags and collapse whitespace in a bounded prefix of an alert."""
    if max_len <= 0:
        return ""
    # Decode entities after tags so escaped markup stays text. Decode one whitespace-
    # separated word at a time so the visible limit also bounds the output buffer.
    plain, word = [], []
    size, in_tag = 0, False
    for char in text[:8192] + " ":
        if in_tag:
            if char == ">":
                in_tag = False
            continue
        if char == "<" or char.isspace():
            if word:
                part = "".join(word)
                try:
                    part = html.unescape(part)
                except ValueError:    # a numeric entity can exceed Python's integer limits
                    pass
                part = " ".join(part.split())
                if part:
                    plain.append(part)
                    size += len(part) + 1
                    if size > max_len + 1:
                        break
                word.clear()
            in_tag = char == "<"
        else:
            word.append(char)
    result = " ".join(plain)
    return result if len(result) <= max_len else result[:max_len - 1].rstrip() + "…"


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
