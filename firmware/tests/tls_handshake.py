"""Real TLS handshakes with identities made by the board's own code (test_tls_identity.c).

The client is set up the way the companion trusts a paired board (companion/src/bureau/tls.py,
docs/WSS_PLAN.md): the board's certificate as the only trust anchor, CERT_REQUIRED, the hostname
checked against the fixed name in every board's certificate, Python's strict X.509 checks on.
Standard library only. Run from firmware/tests after build/test_tls_identity.
"""

import base64
import socket
import ssl
import sys
import tempfile
import threading
from pathlib import Path

SERVER_NAME = "bureau-board.invalid"   # TLS_SERVER_NAME in main/tls_identity.h
BUILD = Path("build")
checks = 0


def check(cond, what):
    global checks
    checks += 1
    if not cond:
        sys.exit(f"tls_handshake: FAILED: {what}")


def pem(der: bytes, label: str) -> str:
    b64 = base64.b64encode(der).decode()
    lines = "\n".join(b64[i:i + 64] for i in range(0, len(b64), 64))
    return f"-----BEGIN {label}-----\n{lines}\n-----END {label}-----\n"


def server_context(name: str) -> ssl.SSLContext:
    crt, key = (BUILD / f"tls_{name}.crt.der").read_bytes(), (BUILD / f"tls_{name}.key.der").read_bytes()
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    with tempfile.NamedTemporaryFile("w", suffix=".pem", delete=False) as f:
        f.write(pem(crt, "CERTIFICATE") + pem(key, "EC PRIVATE KEY"))   # SEC1, as mbedtls_pk_write_key_der
    ctx.load_cert_chain(f.name)
    Path(f.name).unlink()
    return ctx


def client_context(trusted: str) -> ssl.SSLContext:
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)   # CERT_REQUIRED and check_hostname by default
    ctx.minimum_version = ssl.TLSVersion.TLSv1_2
    ctx.verify_flags |= ssl.VERIFY_X509_STRICT
    ctx.load_verify_locations(cadata=(BUILD / f"tls_{trusted}.crt.der").read_bytes())
    return ctx


def handshake(served: str, trusted: str, server_hostname: str) -> str | None:
    """None on success, else the client's error."""
    srv = server_context(served)
    listener = socket.create_server(("127.0.0.1", 0))
    port = listener.getsockname()[1]

    def serve():
        conn, _ = listener.accept()
        try:
            with srv.wrap_socket(conn, server_side=True) as s:
                s.sendall(s.recv(64))
        except (ssl.SSLError, OSError):
            pass

    t = threading.Thread(target=serve, daemon=True)
    t.start()
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=5) as raw, \
                client_context(trusted).wrap_socket(raw, server_hostname=server_hostname) as s:
            s.sendall(b"hello")
            check(s.recv(64) == b"hello", "echo over TLS")
        return None
    except ssl.SSLError as e:
        return str(e)
    finally:
        t.join(5)
        listener.close()


check(handshake("test", "test", SERVER_NAME) is None, "the pinned certificate with the fixed name is accepted")
check(handshake("test", "test", "bureau.local") is None, "its mDNS name is in it too")
err = handshake("test", "test", "evil.example")
check(err is not None and ("hostname" in err.lower() or "match" in err.lower()), f"another name is refused ({err})")
err = handshake("other", "test", SERVER_NAME)
check(err is not None and "verify" in err.lower(), f"another board's certificate is refused ({err})")
print(f"tls handshake tests passed ({checks} checks)")
