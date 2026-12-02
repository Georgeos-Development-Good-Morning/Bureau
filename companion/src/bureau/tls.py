"""How the companion trusts the board over TLS (docs/WSS_PLAN.md, decisions 1 to 4).

The board makes its own self-signed certificate (firmware/main/tls_identity.c). `bureau pair`
saves it as `board-cert.pem` in the config folder, and from then on every connection to the
board (the WebSocket, firmware updates, the debug pages) trusts that certificate alone:
CERT_REQUIRED, the hostname checked against SERVER_NAME (a fixed name in every board's
certificate, so the board's address can be anything), TLS 1.2 or newer. That is full
verification with a pinned trust anchor, not a bypass. A board with another certificate, or
anything in between, fails the connection until the computer pairs again.

The one exception is `peek_certificate()`: at pairing, before anything is trusted, it reads the
certificate the board presents so the person can compare its fingerprint with the one on the
board's screen. Nothing is sent over that connection, and nothing it returns is trusted until the
person says the fingerprints match.

Without a saved certificate (paired before the board had TLS) the companion keeps using plain
ws:// and http:// as before; with one it never falls back to them, and a running companion that
has had a certificate never drops it (board.py re-reads it with the token before every connection;
pairing with an older board needs a restart). Other modules reach the board through the Board
link (board.py), not through these functions. Standard library only.
"""

from __future__ import annotations

import hashlib
import http.client
import os
import ssl
import urllib.request
from pathlib import Path

SERVER_NAME = "bureau-board.invalid"   # TLS_SERVER_NAME in firmware/main/tls_identity.h
TLS_PORT = 443                         # the board's HTTPS port (hub_server.c), `[board] tls_port`
CERT_FILE = "board-cert.pem"
FP_BYTES = 8                           # TLS_FP_BYTES: what a person compares
MAX_CERT_BYTES = 8192                  # the board's is about 500 bytes in DER


class CertificateChanged(OSError):
    """The board presented a certificate other than the saved one."""


def cert_path(folder: Path | None = None) -> Path:
    from .paths import config_dir

    return (folder or config_dir()) / CERT_FILE


def load_cert(folder: Path | None = None) -> str:
    """The saved board certificate (PEM), or "" when there is none or it doesn't read as one."""
    try:
        path = cert_path(folder)
        if path.stat().st_size > MAX_CERT_BYTES:
            return ""
        pem = path.read_text(encoding="ascii")
        ssl.PEM_cert_to_DER_cert(pem)   # raises ValueError if it isn't a certificate
        return pem
    except (OSError, ValueError, UnicodeDecodeError):
        return ""


def save_cert(pem: str, folder: Path | None = None) -> Path:
    """Saves the board's certificate (public, not a secret), replacing any earlier one."""
    ssl.PEM_cert_to_DER_cert(pem)
    path = cert_path(folder)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(pem, encoding="ascii")
    os.replace(tmp, path)
    return path


def forget_cert(folder: Path | None = None) -> bool:
    try:
        cert_path(folder).unlink()
        return True
    except FileNotFoundError:
        return False


def fingerprint(pem_or_der: str | bytes) -> str:
    """The first FP_BYTES of the certificate's SHA-256 as the board shows it: "AB12 CD34 EF56 7890"."""
    der = ssl.PEM_cert_to_DER_cert(pem_or_der) if isinstance(pem_or_der, str) else pem_or_der
    hexed = hashlib.sha256(der).hexdigest()[:2 * FP_BYTES].upper()
    return " ".join(hexed[i:i + 4] for i in range(0, len(hexed), 4))


def board_context(pem: str) -> ssl.SSLContext:
    """A client context that trusts exactly this board certificate and nothing else."""
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)   # CERT_REQUIRED and check_hostname by default
    ctx.minimum_version = ssl.TLSVersion.TLSv1_2
    ctx.verify_flags |= ssl.VERIFY_X509_STRICT
    ctx.load_verify_locations(cadata=pem)
    return ctx


def peek_certificate(host: str, port: int, timeout: float = 10.0) -> str:
    """The certificate the board presents (PEM), read without trusting it (see the module's
    docstring). Straight to the board, never through a proxy. Raises OSError."""
    return ssl.get_server_certificate((host, port), timeout=timeout)


def is_changed(e: BaseException) -> bool:
    """True if `e` (or what caused it) is a certificate the pinned context refused."""
    seen = 0
    while e is not None and seen < 8:
        if isinstance(e, (ssl.SSLCertVerificationError, CertificateChanged)):
            return True
        e = e.__cause__ or e.__context__
        seen += 1
    return False


CHANGED_HINT = ("the board's certificate isn't the one saved when this computer was paired "
                "(a new identity on the board, or something in between): run `bureau pair` again")


class _PinnedConnection(http.client.HTTPSConnection):
    """An HTTPS connection that checks the board's certificate against SERVER_NAME, whatever
    address it was opened to."""

    def connect(self) -> None:
        http.client.HTTPConnection.connect(self)
        self.sock = self._context.wrap_socket(self.sock, server_hostname=SERVER_NAME)


class _PinnedHandler(urllib.request.HTTPSHandler):
    def __init__(self, pem: str) -> None:
        super().__init__(context=board_context(pem))

    def https_open(self, req):
        return self.do_open(_PinnedConnection, req, context=self._context)


def opener(pem: str) -> urllib.request.OpenerDirector:
    """urllib for the board: no proxy (the token travels in a header) and, with a certificate,
    only that certificate trusted."""
    handlers: list[urllib.request.BaseHandler] = [urllib.request.ProxyHandler({})]
    if pem:
        handlers.append(_PinnedHandler(pem))
    return urllib.request.build_opener(*handlers)
