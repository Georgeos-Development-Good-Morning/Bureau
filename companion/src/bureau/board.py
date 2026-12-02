"""The Board link: everything the companion needs to reach one board, in one place.

It owns the address (host, plain port, TLS port), the credentials (the token AND the board's
certificate, always read together), how a WebSocket or HTTP(S) request is made (straight to the
board, never through the system's proxy; with a certificate saved, https/wss trusting that
certificate alone, never plaintext), and how a failure is told apart (certificate changed or
just unreachable). Callers hold a link instead of five loose values.

Credentials are re-read from their source (the OS keychain and the config folder) on every
`refresh()`, which the companion calls before each connection: a `bureau pair` run meanwhile
takes effect on the next connect, and the new token never goes out in clear while a certificate
exists. Standard library only (tls.py has the pinning).
"""

from __future__ import annotations

import logging
import urllib.error
import urllib.request
from typing import Any, Callable

from . import tls

log = logging.getLogger(__name__)

PLAIN_PORT = 80
Credentials = tuple[str, str]   # (token, board certificate PEM or "")


class AuthError(RuntimeError):
    """The board refused this computer's token."""


class BoardBusy(RuntimeError):
    """Another companion has the board: it took over (`replaced`) or keeps it (`busy`)."""

    def __init__(self, code: str, by: str) -> None:
        super().__init__(code)
        self.code = code
        self.by = by

    def describe(self) -> str:
        who = f"another companion (on {self.by})" if self.by else "another companion"
        verb = "took over" if self.code == "replaced" else "is using"
        return f"{who} {verb} the board"


def certificate_changed(e: BaseException | None) -> bool:
    """True if `e` is a refusal of the board's pinned certificate: itself, what caused it, or the
    `reason` urllib wraps it in. The one copy of this check."""
    return tls.is_changed(e) or tls.is_changed(getattr(e, "reason", None))  # type: ignore[arg-type]


def classify(e: BaseException) -> str:
    """"auth" | "busy" | "changed" | "unreachable": what a failure to talk to the board means."""
    if isinstance(e, AuthError):
        return "auth"
    if isinstance(e, BoardBusy):
        return "busy"
    if certificate_changed(e):
        return "changed"
    return "unreachable"


def stored_credentials() -> Credentials:
    """The token (keychain, or $BUREAU_TOKEN) and the saved certificate, as `bureau pair` left them."""
    from . import config

    return config.get_token(), tls.load_cert()


class BoardLink:
    """Where the board is and how to reach it. `source` (optional) returns fresh credentials."""

    def __init__(self, host: str = "bureau.local", port: int = PLAIN_PORT, tls_port: int = tls.TLS_PORT, *,
                 token: str = "", cert: str = "", source: Callable[[], Credentials] | None = None,
                 port_override: int | None = None) -> None:
        self.host, self.port, self.tls_port = host, port, tls_port
        # `--port N`: the port the connection actually uses, whichever it is (see active_port).
        self.port_override = port_override
        self.token, self.cert = token, cert
        self._source = source
        self._opener: tuple[str, urllib.request.OpenerDirector] | None = None

    @classmethod
    def from_config(cls, cfg: Any, *, host: str | None = None, port: int | None = None,
                    source: Callable[[], Credentials] | None = None) -> "BoardLink":
        """The link a loaded Config describes; `host`/`port` are the command line's overrides."""
        return cls(host or cfg.host, cfg.port, cfg.tls_port, token=cfg.token, cert=cfg.board_cert,
                   source=source, port_override=port)

    # -- credentials ---------------------------------------------------------------------------
    def refresh(self) -> bool:
        """Reads the token and certificate again from the source. True if either changed.

        An empty value never replaces a saved one (a failed keychain read must not sign us out),
        and a certificate is never dropped: a link that has had one never goes back to plaintext
        (pairing with an older board needs a restart)."""
        if self._source is None:
            return False
        try:
            token, cert = self._source()
        except Exception as e:
            log.debug("couldn't read the credentials again: %s", e)
            return False
        changed = False
        if token and token != self.token:
            from . import redact

            redact.install([token])   # kept out of the logs like the first one
            self.token, changed = token, True
        if cert and cert != self.cert:
            self.cert, changed = cert, True
        return changed

    @property
    def encrypted(self) -> bool:
        return bool(self.cert)

    # -- address -------------------------------------------------------------------------------
    @property
    def active_port(self) -> int:
        """The port a connection goes to now: `--port` if given, else the TLS port once the
        board's certificate is saved, else the plain port."""
        if self.port_override:
            return self.port_override
        return self.tls_port if self.cert else self.port

    @property
    def url(self) -> str:
        """The WebSocket address. Never plaintext once the board's certificate is saved."""
        return f"{'wss' if self.cert else 'ws'}://{self.host}:{self.active_port}/ws"

    @property
    def base_url(self) -> str:
        """Where the board's HTTP endpoints are: https with a saved certificate, else http."""
        return f"{'https' if self.cert else 'http'}://{self.host}:{self.active_port}"

    # -- making requests -----------------------------------------------------------------------
    def connect_args(self) -> dict[str, Any]:
        """websockets.connect() arguments: no proxy (`hello` carries the token), and with a
        certificate wss trusting that certificate alone."""
        args: dict[str, Any] = {"proxy": None}
        if self.cert:
            args.update(ssl=tls.board_context(self.cert), server_hostname=tls.SERVER_NAME)
        return args

    def opener(self) -> urllib.request.OpenerDirector:
        if self._opener is None or self._opener[0] != self.cert:
            self._opener = (self.cert, tls.opener(self.cert))
        return self._opener[1]

    def request(self, method: str, path: str, *, headers: dict[str, str] | None = None,
                data: bytes | None = None, timeout: float = 10.0, limit: int = 2048,
                opener: urllib.request.OpenerDirector | None = None) -> tuple[int, bytes]:
        """(status, body of at most limit+1 bytes) of an HTTP(S) request to the board, with the
        token in X-Bureau-Token. HTTP error statuses are returned, not raised; a board that can't
        be reached raises OSError / urllib.error.URLError (classify() says why)."""
        req = urllib.request.Request(f"{self.base_url}{path}", data=data, method=method,
                                     headers={"X-Bureau-Token": self.token, **(headers or {})})
        try:
            with (opener or self.opener()).open(req, timeout=timeout) as resp:
                return resp.status, resp.read(limit + 1)
        except urllib.error.HTTPError as e:
            return e.code, e.read(2048)
