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

import urllib.error
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable

from . import tls

PLAIN_PORT = 80


class AuthError(RuntimeError):
    """The board refused this computer's token."""


class CredentialError(RuntimeError):
    """The local board credential and certificate cannot safely be used together."""


def validate_token(token: str) -> None:
    if not token:
        raise AuthError("no board token")
    if any(not 32 < ord(c) < 127 for c in token):
        raise CredentialError("the board token contains invalid characters")


@dataclass(frozen=True)
class Generation:
    token: str = field(default="", repr=False)
    cert: str = ""
    transport: str = "legacy"
    cert_sha256: str = ""
    error: CredentialError | None = None

    def check(self, *, pairing: bool = False) -> None:
        if self.error:
            raise self.error
        if not pairing:
            validate_token(self.token)
        if self.transport == "tls":
            try:
                digest = tls.cert_sha256(self.cert)
            except ValueError:
                digest = ""
            if not digest or digest != self.cert_sha256:
                raise CredentialError("the saved board certificate is missing or does not match the "
                                      "board credential; run `bureau pair` again")
        elif self.transport == "plaintext" and self.cert:
            raise CredentialError("the saved board certificate conflicts with the plaintext credential; "
                                  "run `bureau pair` again")


Credentials = Generation | tuple[str, str]


def read_credentials(folder: Path | None = None, *, use_environment: bool = True) -> Generation:
    """Read the pin before the keychain generation. A partial update fails the binding check."""
    from . import config

    cert = ""
    try:
        cert = tls.load_cert(folder)
        cred = (config.get_board_credential(cert_pem=cert, folder=folder) if use_environment
                else config.stored_board_credential())
        return Generation(cred.token, cert, cred.transport, cred.cert_sha256)
    except (CredentialError, tls.CertError) as e:
        return Generation(cert=cert, error=CredentialError(str(e)))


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
    """Classify a failure to talk to the board."""
    if isinstance(e, CredentialError):
        return "credentials"
    if isinstance(e, AuthError):
        return "auth"
    if isinstance(e, BoardBusy):
        return "busy"
    if certificate_changed(e):
        return "changed"
    return "unreachable"


def stored_credentials() -> Generation:
    """The token (keychain, or $BUREAU_TOKEN) and the saved certificate, as `bureau pair` left them."""
    return read_credentials()


class BoardLink:
    """Where the board is and how to reach it. `source` (optional) returns fresh credentials."""

    def __init__(self, host: str = "bureau.local", port: int = PLAIN_PORT, tls_port: int = tls.TLS_PORT, *,
                 token: str = "", cert: str = "", source: Callable[[], Credentials] | None = None,
                 port_override: int | None = None, transport: str = "legacy", cert_sha256: str = "",
                 credential_error: CredentialError | None = None) -> None:
        self.host, self.port, self.tls_port = host, port, tls_port
        # `--port N`: the port the connection actually uses, whichever it is (see active_port).
        self.port_override = port_override
        self._generation = Generation(token, cert, transport, cert_sha256, credential_error)
        self._last_cert = cert
        self._source = source
        self._opener: tuple[str, urllib.request.OpenerDirector] | None = None
        if source is not None:
            self.refresh()

    @classmethod
    def from_config(cls, cfg: Any, *, host: str | None = None, port: int | None = None,
                    source: Callable[[], Credentials] | None = None) -> "BoardLink":
        """The link a loaded Config describes; `host`/`port` are the command line's overrides."""
        link = cls(host or cfg.host, cfg.port, cfg.tls_port, token=cfg.token, cert=cfg.board_cert,
                   transport=cfg.board_transport, cert_sha256=cfg.board_cert_sha256,
                   credential_error=cfg.credential_error, port_override=port)
        link._source = source   # config.load() already read this generation
        return link

    # -- credentials ---------------------------------------------------------------------------
    def refresh(self) -> bool:
        """Replace the complete credential generation after reading its source."""
        if self._source is None:
            return False
        try:
            fresh = self._source()
            generation = fresh if isinstance(fresh, Generation) else Generation(*fresh)
        except Exception:
            generation = Generation(error=CredentialError("couldn't refresh the board credentials"))
        if (self._last_cert and generation.transport == "legacy" and not generation.error
                and generation.cert != self._last_cert):
            generation = Generation(error=CredentialError("the saved board certificate changed or "
                                                           "disappeared; run `bureau pair` again"))
        if generation.cert:
            try:
                generation.check(pairing=True)
            except CredentialError:
                pass
            else:
                self._last_cert = generation.cert
        if generation.token and generation.token != self.token:
            from . import redact

            redact.install([generation.token])
        changed = generation != self._generation
        self._generation = generation
        return changed

    @property
    def token(self) -> str:
        return self._generation.token

    @property
    def cert(self) -> str:
        return self._generation.cert

    @property
    def credential_error(self) -> CredentialError | None:
        try:
            self.check_credentials()
        except CredentialError as e:
            return e
        except AuthError:
            pass
        return None

    def check_credentials(self, *, pairing: bool = False) -> None:
        self._generation.check(pairing=pairing)

    def snapshot(self) -> "BoardLink":
        """An independent link for one operation, fixed to this address and generation."""
        g = self._generation
        return BoardLink(self.host, self.port, self.tls_port, port_override=self.port_override,
                         token=g.token, cert=g.cert, transport=g.transport, cert_sha256=g.cert_sha256,
                         credential_error=g.error)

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
    def connect_args(self, *, pairing: bool = False) -> dict[str, Any]:
        """websockets.connect() arguments: no proxy (`hello` carries the token), explicit host/port
        so websockets rejects cross-origin redirects, and with a certificate wss trusting that
        certificate alone."""
        self.check_credentials(pairing=pairing)
        args: dict[str, Any] = {"proxy": None, "host": self.host.strip("[]"), "port": self.active_port}
        if self.cert:
            args.update(ssl=tls.board_context(self.cert), server_hostname=tls.SERVER_NAME)
        return args

    def opener(self, cert: str | None = None) -> urllib.request.OpenerDirector:
        cert = self.cert if cert is None else cert
        cached = self._opener
        if cached is None or cached[0] != cert:
            self._opener = cached = (cert, tls.opener(cert))
        return cached[1]

    def request(self, method: str, path: str, *, headers: dict[str, str] | None = None,
                data: bytes | None = None, timeout: float = 10.0, limit: int = 2048,
                opener: urllib.request.OpenerDirector | None = None) -> tuple[int, bytes]:
        """(status, body of at most limit+1 bytes) of an HTTP(S) request to the board, with the
        token in X-Bureau-Token. HTTP error statuses are returned, not raised; a board that can't
        be reached raises OSError / urllib.error.URLError (classify() says why)."""
        g = self._generation
        g.check()
        if not path.startswith("/") or any(c in path for c in "\r\n\x00"):
            raise ValueError("invalid board request path")
        port = self.port_override or (self.tls_port if g.cert else self.port)
        scheme = "https" if g.cert else "http"
        req = urllib.request.Request(f"{scheme}://{self.host}:{port}{path}", data=data, method=method,
                                     headers=headers or {})
        req.remove_header("X-bureau-token")
        req.add_unredirected_header("X-Bureau-Token", g.token)
        try:
            with (opener or self.opener(g.cert)).open(req, timeout=timeout) as resp:
                return resp.status, resp.read(limit + 1)
        except urllib.error.HTTPError as e:
            if 300 <= e.code < 400:
                e.close()
                return e.code, b""
            with e:
                return e.code, e.read(2048)
