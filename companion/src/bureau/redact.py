"""Keeping secrets out of logs and `bureau doctor` output.

Secrets here are the board token, the STM and Transit app keys, the GitHub token and calendar
feed addresses (a Google/iCloud "secret address" is a password in a URL).
"""

from __future__ import annotations

import logging
import urllib.parse
from typing import Iterable


def redact_url(url: str) -> str:
    """Scheme and host only: 'https://calendar.google.com/…'. No user, password, path or query."""
    try:
        parts = urllib.parse.urlsplit(url)
    except ValueError:
        return "<bad url>"
    host = parts.hostname or ""
    if not parts.scheme or not host:
        return "<url>"
    port = f":{parts.port}" if parts.port else ""
    tail = "/…" if (parts.path not in ("", "/") or parts.query or parts.fragment) else ""
    return f"{parts.scheme}://{host}{port}{tail}"


def describe_secret(value: str) -> str:
    """'set (40 chars)' / 'not set'. Never any of the characters themselves."""
    return f"set ({len(value)} chars)" if value else "not set"


def scrub(value: object, secrets: Iterable[str]) -> str:
    """Remove secrets before shortening or sanitizing text for display."""
    text = str(value)
    for secret in sorted({s for s in secrets if s}, key=len, reverse=True):
        text = text.replace(secret, "***")
    return text


class SecretFilter(logging.Filter):
    """Replaces known secret strings in every log record that passes through a handler."""

    def __init__(self, secrets: Iterable[str] = ()) -> None:
        super().__init__()
        self.secrets: set[str] = set()
        self.add(secrets)

    def add(self, secrets: Iterable[str]) -> None:
        # Very short values would mangle ordinary words; nothing real is that short.
        self.secrets |= {s for s in secrets if s and len(s) >= 4}

    def filter(self, record: logging.LogRecord) -> bool:
        if not self.secrets:
            return True
        try:
            msg = record.getMessage()
        except Exception:
            msg = None
        if msg is not None:
            clean = self._scrub(msg)
            if clean != msg:
                record.msg, record.args = clean, None
        # Tracebacks and stack dumps hold exception texts (a URL with a token, say):
        # format the exception now, scrub it, and keep only the scrubbed text.
        if record.exc_info:
            try:
                record.exc_text = logging.Formatter().formatException(record.exc_info)
            except Exception:
                record.exc_text = "<traceback unavailable>"
            record.exc_info = None
        if record.exc_text:
            record.exc_text = self._scrub(record.exc_text)
        if record.stack_info:
            record.stack_info = self._scrub(record.stack_info)
        return True

    def _scrub(self, text: str) -> str:
        return scrub(text, self.secrets)


def install(secrets: Iterable[str]) -> SecretFilter:
    """Attach (or extend) the filter on every root handler, so third-party loggers are covered too."""
    root = logging.getLogger()
    for h in root.handlers:
        for f in h.filters:
            if isinstance(f, SecretFilter):
                f.add(secrets)
                break
        else:
            h.addFilter(SecretFilter(secrets))
    existing = next((f for h in root.handlers for f in h.filters if isinstance(f, SecretFilter)), None)
    return existing or SecretFilter(secrets)
