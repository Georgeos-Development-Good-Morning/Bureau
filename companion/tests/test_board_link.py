"""The Board link (board.py): one address, one pair of credentials, and the reconnect policy
(app.next_step) that decides what to do after each attempt."""

from __future__ import annotations

import asyncio
import contextlib
import logging

import pytest

from bureau import app as app_mod
from bureau import providers, tls
from bureau.app import Companion, connecting, next_step
from bureau.board import AuthError, BoardBusy, BoardLink, CredentialError, classify
from bureau.config import Config


# ---- the address -----------------------------------------------------------------------------
def test_address_follows_the_certificate():
    link = BoardLink("b.local", 80, 443, token="t")
    assert link.url == "ws://b.local:80/ws" and link.base_url == "http://b.local:80"
    link = BoardLink("b.local", 80, 443, token="t", cert="PEM")
    assert link.url == "wss://b.local:443/ws" and link.base_url == "https://b.local:443"


@pytest.mark.parametrize("cert, expected", [("", "ws://h:9000/ws"), ("PEM", "wss://h:9000/ws")])
def test_port_option_is_the_port_actually_used(cert, expected):
    """`--port N`: the TLS port once a certificate is saved, else the plain port: never ignored."""
    cfg = Config(host="x", port=80, tls_port=443, board_cert=cert)
    assert BoardLink.from_config(cfg, host="h", port=9000).url == expected


def test_without_the_port_option_the_config_decides():
    cfg = Config(host="h", port=81, tls_port=8443, board_cert="PEM")
    assert BoardLink.from_config(cfg).url == "wss://h:8443/ws"
    assert BoardLink.from_config(Config(host="h", port=81)).url == "ws://h:81/ws"


def test_connect_args_never_use_a_proxy_and_pin_the_certificate(tmp_path):
    pytest.importorskip("cryptography")
    from bureau.tools.mock_board import make_identity

    assert BoardLink(token="t").connect_args() == {"proxy": None, "host": "bureau.local", "port": 80}
    crt, _ = make_identity(tmp_path, "b", "bureau")
    args = BoardLink(token="t", cert=crt.read_text()).connect_args()
    assert args["proxy"] is None and args["server_hostname"] == tls.SERVER_NAME and "ssl" in args


# ---- credentials ------------------------------------------------------------------------------
def test_a_certificate_is_never_dropped_in_process():
    creds = {"v": ("t1", "PEM")}
    link = BoardLink(source=lambda: creds["v"])
    creds["v"] = ("t2", "")           # pairing without TLS meanwhile: needs a restart, never plaintext
    assert link.refresh() is True
    with pytest.raises(CredentialError):
        link.connect_args()


def test_failures_are_classified():
    import ssl

    assert classify(AuthError("x")) == "auth"
    assert classify(CredentialError("x")) == "credentials"
    assert classify(BoardBusy("busy", "")) == "busy"
    assert classify(ssl.SSLCertVerificationError()) == "changed"
    assert classify(ConnectionRefusedError()) == "unreachable"


# ---- re-pairing while the companion runs (bug: the new token went out over ws://) --------------
async def test_repairing_mid_run_uses_the_new_certificate_and_never_sends_the_token_in_clear(monkeypatch):
    creds = {"v": ("old-token", "")}      # paired before TLS
    link = BoardLink("127.0.0.1", 1, 2, source=lambda: creds["v"], token="old-token")
    seen: list[tuple[str, str, bool]] = []

    @contextlib.asynccontextmanager
    async def connect(url, **kw):
        seen.append((url, link.token, "ssl" in kw))
        yield None
        raise AssertionError("not reached")

    async def stop(_):
        raise asyncio.CancelledError

    monkeypatch.setattr(app_mod.websockets, "connect", connect)
    monkeypatch.setattr(tls, "board_context", lambda pem: object())
    c = Companion(Config(host="127.0.0.1"), providers.load(), link)

    async def session(ws):
        raise ConnectionResetError("closed")

    monkeypatch.setattr(c, "session", session)
    sleeps = []

    async def fake_sleep(s):
        sleeps.append(s)
        if len(sleeps) == 1:
            creds["v"] = ("new-token", "PEM")   # `bureau pair` ran: token and certificate together
        else:
            raise asyncio.CancelledError

    monkeypatch.setattr(app_mod.asyncio, "sleep", fake_sleep)
    with pytest.raises(asyncio.CancelledError):
        await c.run()
    assert seen[0][0].startswith("ws://") and seen[0][1] == "old-token" and not seen[0][2]
    assert seen[1][0] == "wss://127.0.0.1:2/ws" and seen[1][1] == "new-token" and seen[1][2]


# ---- the reconnect policy: no sockets --------------------------------------------------------
@pytest.mark.parametrize("outcome, delay, session_s, yielding, kw, want", [
    # outcome, backoff, session length, yielding -> (state, sleep, next delay, log level, keep yielding)
    ("lost", 1.0, None, False, {}, (None, 1.0, 2.0, logging.WARNING, False)),
    ("lost", 16.0, None, False, {}, (None, 16.0, 30.0, logging.WARNING, False)),
    ("lost", 30.0, None, False, {}, (None, 30.0, 30.0, logging.WARNING, False)),
    ("lost", 4.0, None, True, {}, (None, 4.0, 8.0, logging.DEBUG, True)),      # quiet while yielding
    ("lost", 8.0, 31.0, False, {}, (None, 1.0, 2.0, logging.WARNING, False)),  # stable session: reset
    ("lost", 8.0, 5.0, False, {}, (None, 8.0, 16.0, logging.WARNING, False)),  # dropped at once: keep growing
    ("closed", 2.0, 1.0, False, {}, (None, 2.0, 4.0, None, False)),
    ("crashed", 2.0, None, False, {}, (None, 2.0, 4.0, logging.ERROR, False)),
    ("auth", 1.0, None, True, {}, ("error", 30.0, 30.0, logging.ERROR, False)),
    ("auth", 8.0, None, False, {"credentials_changed": True}, ("error", 1.0, 2.0, logging.INFO, False)),
    ("certificate", 1.0, None, True, {}, ("error", 30.0, 30.0, logging.ERROR, False)),
    ("busy", 8.0, None, False, {"detail": "another companion took over the board"},
     ("busy", app_mod.BUSY_RETRY_S, 1.0, logging.WARNING, True)),
])
def test_next_step(outcome, delay, session_s, yielding, kw, want):
    step = next_step(outcome, delay, session_s, yielding, **kw)
    assert (step.state, step.sleep_s, step.delay, step.log_level, step.keep_yielding) == want
    if outcome == "busy":
        assert step.detail == kw["detail"]
    if step.state == "error":
        assert "pair again" in step.detail


def test_connecting_is_quiet_while_yielding_and_keeps_an_error_on_show():
    assert connecting(False, "connecting") == (logging.INFO, True)
    assert connecting(True, "busy") == (logging.DEBUG, False)
    assert connecting(False, "error") == (logging.INFO, False)
