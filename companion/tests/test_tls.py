"""The companion trusting the board over TLS (tls.py, docs/WSS_PLAN.md phase 4).

Identities are made per test by the mock board's make_identity(), shaped like the board's own
(firmware/main/tls_identity.c); no key material lives in the repository.
"""

from __future__ import annotations

import asyncio
import hashlib
import http.server
import json
import socket
import ssl
import struct
import threading

import pytest
import websockets

from bureau.board import BoardLink
from bureau import debug, ota, pairing, providers, tls
from bureau.app import Companion
from bureau.config import Config
from bureau.tools.mock_board import MockBoard, make_identity, server_context

pytest.importorskip("cryptography")


@pytest.fixture
def board_id(tmp_path):
    crt, key = make_identity(tmp_path / "board", "board", "bureau")
    return crt.read_text(), crt, key


@pytest.fixture
def other_id(tmp_path):
    crt, key = make_identity(tmp_path / "other", "other", "desk-2")
    return crt.read_text(), crt, key


# ---- the pieces ---------------------------------------------------------------------------------
def test_fingerprint_is_the_start_of_the_sha256(board_id):
    pem, _, _ = board_id
    der = ssl.PEM_cert_to_DER_cert(pem)
    fp = tls.fingerprint(pem)
    assert fp == tls.fingerprint(der)
    assert fp.replace(" ", "") == hashlib.sha256(der).hexdigest()[:16].upper()
    assert len(fp) == 19 and fp.count(" ") == 3


def test_saved_certificate_roundtrip(tmp_path, board_id):
    pem, _, _ = board_id
    assert tls.load_cert(tmp_path) == ""
    tls.save_cert(pem, tmp_path)
    assert tls.load_cert(tmp_path) == pem
    assert tls.forget_cert(tmp_path) and tls.load_cert(tmp_path) == ""
    assert not tls.forget_cert(tmp_path)
    (tmp_path / tls.CERT_FILE).write_text("not a certificate")
    with pytest.raises(tls.CertError, match="malformed"):
        tls.load_cert(tmp_path)
    with pytest.raises(ValueError):
        tls.save_cert("nope", tmp_path)


def test_config_url_never_plaintext_with_a_certificate(board_id):
    pem, _, _ = board_id
    assert BoardLink("b.local", 80).url == "ws://b.local:80/ws"
    assert BoardLink("b.local", 80, 8443, cert=pem).url == "wss://b.local:8443/ws"
    assert BoardLink("b.local", 80).base_url == "http://b.local:80"
    assert BoardLink("b.local", 80, 443, cert=pem).base_url == "https://b.local:443"


def test_config_loads_the_saved_certificate(tmp_path, board_id):
    from bureau import config

    pem, _, _ = board_id
    (tmp_path / "config.toml").write_text('[board]\nhost = "b.local"\ntls_port = 8443\n')
    assert config.load(tmp_path / "config.toml").board_cert == ""
    tls.save_cert(pem, tmp_path)
    cfg = config.load(tmp_path / "config.toml")
    assert cfg.board_cert == pem and cfg.tls_port == 8443 and BoardLink.from_config(cfg).url.startswith("wss://")


# ---- handshakes ---------------------------------------------------------------------------------
def _tls_echo(crt, key):
    """A one-connection TLS server; returns its port."""
    ctx = server_context(crt, key)
    listener = socket.create_server(("127.0.0.1", 0))

    def serve():
        with listener:
            conn, _ = listener.accept()
            try:
                with ctx.wrap_socket(conn, server_side=True) as s:
                    s.sendall(s.recv(16))
            except (ssl.SSLError, OSError):
                pass

    threading.Thread(target=serve, daemon=True).start()
    return listener.getsockname()[1]


def _connect(port, pem, name=tls.SERVER_NAME):
    with socket.create_connection(("127.0.0.1", port), timeout=5) as raw, \
            tls.board_context(pem).wrap_socket(raw, server_hostname=name) as s:
        s.sendall(b"hi")
        return s.recv(16)


def test_only_the_saved_certificate_is_trusted(board_id, other_id):
    pem, crt, key = board_id
    assert _connect(_tls_echo(crt, key), pem) == b"hi"
    with pytest.raises(ssl.SSLCertVerificationError):
        _connect(_tls_echo(other_id[1], other_id[2]), pem)        # another board
    with pytest.raises(ssl.SSLCertVerificationError):
        _connect(_tls_echo(crt, key), pem, name="evil.example")   # its name is checked


def test_peek_reads_the_certificate_without_trusting_it(board_id):
    pem, crt, key = board_id
    got = tls.peek_certificate("127.0.0.1", _tls_echo(crt, key), timeout=5)
    assert tls.fingerprint(got) == tls.fingerprint(pem)


def test_is_changed_follows_causes():
    try:
        try:
            raise ssl.SSLCertVerificationError("nope")
        except ssl.SSLCertVerificationError as e:
            raise OSError("wrapped") from e
    except OSError as outer:
        assert tls.is_changed(outer)
    assert not tls.is_changed(OSError("connection refused"))


# ---- the WebSocket ------------------------------------------------------------------------------
async def _serve_tls(board, crt, key):
    server = await websockets.serve(board.handler, "127.0.0.1", 0, ssl=server_context(crt, key))
    return server, server.sockets[0].getsockname()[1]


async def test_pair_over_wss_then_sign_in(board_id):
    pem, crt, key = board_id
    board = MockBoard("old", quiet=True)
    board.pair_code = "482913"
    server, port = await _serve_tls(board, crt, key)
    try:
        token = await pairing.request_token(BoardLink("127.0.0.1", 1, port, cert=pem), "482913", "laptop", "0.1.0", "linux")
        assert board.token == token and board.paired == ["laptop"]
        cfg = Config(host="127.0.0.1", port=1, tls_port=port, token=token, board_cert=pem)
        task = asyncio.create_task(Companion(cfg, providers.load()).run(once=True))
        await asyncio.sleep(1.5)
        task.cancel()
        assert board.hello is not None and board.hello.data["token"] == token
    finally:
        server.close()


async def test_pairing_refuses_another_boards_certificate(board_id, other_id):
    board = MockBoard("old", quiet=True)
    board.pair_code = "482913"
    server, port = await _serve_tls(board, other_id[1], other_id[2])
    try:
        with pytest.raises(OSError) as e:
            await pairing.request_token(BoardLink("127.0.0.1", 1, port, cert=board_id[0]), "482913", "laptop", "0", "linux")
        assert tls.is_changed(e.value)
        assert board.paired == [] and board.pair_code == "482913"   # the code never left this computer
    finally:
        server.close()


async def test_no_fallback_to_plaintext_once_paired(board_id):
    """A board (or anything else) answering only plain ws:// gets nothing from a companion that has
    the board's certificate: not the token, not a hello."""
    board = MockBoard("tok", quiet=True)
    server = await websockets.serve(board.handler, "127.0.0.1", 0)   # plaintext only
    port = server.sockets[0].getsockname()[1]
    try:
        cfg = Config(host="127.0.0.1", port=port, tls_port=port, token="tok", board_cert=board_id[0])
        assert BoardLink.from_config(cfg).url.startswith("wss://")
        await asyncio.wait_for(Companion(cfg, providers.load()).run(once=True), 10)
        assert board.hello is None
    finally:
        server.close()


async def test_a_changed_certificate_is_reported_and_never_signed_in(board_id, other_id):
    board = MockBoard("tok", quiet=True)
    server, port = await _serve_tls(board, other_id[1], other_id[2])
    try:
        comp = Companion(Config(host="127.0.0.1", port=1, tls_port=port, token="tok", board_cert=board_id[0]),
                         providers.load())
        await asyncio.wait_for(comp.run(once=True), 10)
        assert board.hello is None
        assert comp.state == "error" and "certificate" in comp.state_detail
    finally:
        server.close()


# ---- `bureau pair` ------------------------------------------------------------------------------
def _run_pair(port, answers, peek, saved, tmp_path, tls_said=True, saved_cert="", plaintext=False):
    found = [pairing.Board("Bureau", "127.0.0.1", 1, "127.0.0.1", tls_port=port if tls_said else 0)]
    out: list[str] = []
    it = iter(answers)
    code = pairing.run(None, None, "bureau.local", 80, "laptop", ask=lambda _: next(it),
                       save=lambda t: saved.update(token=t), find=lambda: found, out=out.append,
                       cfg_tls_port=port, peek=peek,
                       save_cert=lambda pem: saved.update(cert=pem),
                       forget_cert=lambda: saved.update(forgot=True),
                       load_cert=lambda: saved_cert, plaintext=plaintext)
    return code, out


def _board_thread(board, crt, key):
    """The TLS mock board in its own loop/thread, for the blocking `bureau pair` command."""
    ready = threading.Event()
    box: dict = {}

    def run():
        loop = asyncio.new_event_loop()
        box["loop"] = loop

        async def main():
            server, port = await _serve_tls(board, crt, key)
            box["server"], box["port"] = server, port
            ready.set()
            await server.wait_closed()

        loop.run_until_complete(main())

    threading.Thread(target=run, daemon=True).start()
    assert ready.wait(10)
    return box


def _stop(box):
    box["loop"].call_soon_threadsafe(box["server"].close)


def test_pair_command_over_tls(board_id, tmp_path):
    pem, crt, key = board_id
    board = MockBoard("old", quiet=True)
    board.pair_code = "482913"
    box = _board_thread(board, crt, key)
    try:
        saved: dict = {}
        code, out = _run_pair(box["port"], ["y", "482913"], tls.peek_certificate, saved, tmp_path)
        assert code == 0, out
        assert saved["cert"] == pem.replace("\r\n", "\n") or tls.fingerprint(saved["cert"]) == tls.fingerprint(pem)
        assert saved["token"] == board.token and "forgot" not in saved
        assert any(tls.fingerprint(pem) in line for line in out)
        assert any("encrypted" in line for line in out)
    finally:
        _stop(box)


def test_pair_command_stops_when_the_fingerprints_differ(board_id, tmp_path):
    pem, crt, key = board_id
    board = MockBoard("old", quiet=True)
    board.pair_code = "482913"
    box = _board_thread(board, crt, key)
    try:
        saved: dict = {}
        code, out = _run_pair(box["port"], ["n"], tls.peek_certificate, saved, tmp_path)
        assert code == 1 and saved == {}
        assert board.pair_code == "482913" and board.paired == []   # no code was sent
    finally:
        _stop(box)


def test_pair_command_wont_drop_to_plaintext_when_the_board_said_tls(tmp_path):
    def refused(host, port, timeout=10.0):
        raise ConnectionRefusedError("refused")

    saved: dict = {}
    code, out = _run_pair(9, ["482913"], refused, saved, tmp_path)
    assert code == 1 and saved == {}
    assert any("not pairing without encryption" in line for line in out)


def _plain_request(monkeypatch):
    async def fake_request(link, code, name, version, os_name, timeout=10.0):
        assert not link.cert and link.active_port == 1
        return "f" * 64

    monkeypatch.setattr(pairing, "request_token", fake_request)


def _no_peek(*a, **k):
    raise AssertionError("an older board isn't asked for a certificate")


def _failing_peek(*a, **k):
    raise OSError("connection refused")


def test_pair_command_with_an_older_board_and_no_saved_cert_pairs_in_plaintext(tmp_path, monkeypatch):
    """No `tls=` in its mDNS record and nothing saved: paired over ws:// as before."""
    _plain_request(monkeypatch)
    saved: dict = {}
    code, out = _run_pair(0, ["482913"], _no_peek, saved, tmp_path, tls_said=False, plaintext=True)
    assert code == 0, out
    assert saved == {"token": "f" * 64, "forgot": True}
    assert any("WITHOUT encryption" in line for line in out)


def test_pair_command_failing_probe_without_saved_cert_pairs_in_plaintext(tmp_path, monkeypatch):
    _plain_request(monkeypatch)
    saved: dict = {}
    code, out = _run_pair(9, ["482913"], _failing_peek, saved, tmp_path, tls_said=False, plaintext=True)
    assert code == 0, out
    assert saved["token"] == "f" * 64


def test_pair_command_with_saved_cert_refuses_when_tls_probe_fails(tmp_path, monkeypatch):
    _plain_request(monkeypatch)
    saved: dict = {}
    code, out = _run_pair(9, ["482913"], _failing_peek, saved, tmp_path, tls_said=False, saved_cert="PEM")
    assert code == 1, out
    assert saved == {}   # cert not forgotten, token not saved
    assert any("--plaintext" in line for line in out)


def test_pair_command_with_saved_cert_refuses_when_mdns_has_no_tls(tmp_path, monkeypatch):
    _plain_request(monkeypatch)
    saved: dict = {}
    code, out = _run_pair(0, ["482913"], _no_peek, saved, tmp_path, tls_said=False, saved_cert="PEM")
    assert code == 1, out
    assert saved == {}


def test_pair_command_with_saved_cert_and_plaintext_flag_forgets_it(tmp_path, monkeypatch):
    _plain_request(monkeypatch)
    saved: dict = {}
    code, out = _run_pair(0, ["482913"], _no_peek, saved, tmp_path, tls_said=False, saved_cert="PEM",
                          plaintext=True)
    assert code == 0, out
    assert saved == {"token": "f" * 64, "forgot": True}
    assert any("WITHOUT encryption" in line for line in out)


# ---- updates and debug pages over https ---------------------------------------------------------
class _BoardHTTP(http.server.BaseHTTPRequestHandler):
    seen: list[tuple[str, str, str]] = []

    def log_message(self, *a):
        pass

    def _reply(self, status, body, ctype="application/json"):
        data = body.encode() if isinstance(body, str) else body
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        n = int(self.headers.get("Content-Length", 0))
        self.rfile.read(n)
        _BoardHTTP.seen.append(("POST", self.path, self.headers.get("X-Bureau-Token", "")))
        if self.path == "/update/request":
            self._reply(200, json.dumps({"id": "0123456789abcdef", "state": "allowed", "wait_s": 60}))
        else:
            self._reply(200, "updated; the board is restarting\n", "text/plain")

    def do_GET(self):
        _BoardHTTP.seen.append(("GET", self.path, self.headers.get("X-Bureau-Token", "")))
        self._reply(200, json.dumps({"heap": {}, "frames": {}}))


@pytest.fixture
def https_board(board_id):
    _BoardHTTP.seen = []
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _BoardHTTP)
    srv.socket = server_context(board_id[1], board_id[2]).wrap_socket(srv.socket, server_side=True)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    yield srv.server_address[1]
    srv.shutdown()


def test_update_over_https_with_the_saved_certificate(board_id, https_board):
    pem = board_id[0]
    link = BoardLink("127.0.0.1", 1, https_board, token="tok", cert=pem)
    asked = ota.ask_board(link)
    assert asked.kind == "allowed" and asked.grant == "0123456789abcdef"
    result = ota.post_image(link, b"\xe9" + b"\0" * 64, grant=asked.grant)
    assert result.kind == "installed", result.message
    assert [(m, p) for m, p, _ in _BoardHTTP.seen] == [("POST", "/update/request"), ("POST", "/update")]
    assert all(t == "tok" for _, _, t in _BoardHTTP.seen)


def test_update_refuses_another_boards_certificate(other_id, https_board):
    link = BoardLink("127.0.0.1", 1, https_board, token="tok", cert=other_id[0])
    asked = ota.ask_board(link)
    assert asked.kind == "error" and "pair" in asked.message
    result = ota.post_image(link, b"\xe9")
    assert result.kind == "failed" and "pair" in result.message
    assert _BoardHTTP.seen == []   # the token never left this computer


def test_debug_pages_over_https(board_id, other_id, https_board, capsys):
    assert debug.perf(BoardLink("127.0.0.1", 1, https_board, token="tok", cert=board_id[0]))
    assert _BoardHTTP.seen == [("GET", "/debug/perf", "tok")]
    assert not debug.perf(BoardLink("127.0.0.1", 1, https_board, token="tok", cert=other_id[0]))
    assert "pair" in capsys.readouterr().out


# ---- mDNS: the board's `tls` TXT entry ----------------------------------------------------------
def _name(n: str) -> bytes:
    return b"".join(bytes([len(p)]) + p.encode() for p in n.split(".")) + b"\0"


def test_mdns_txt_says_tls():
    inst = "Bureau._bureau._tcp.local"
    hdr = struct.pack("!HHHHHH", 0, 0x8400, 0, 1, 0, 3)
    ptr_rdata = _name(inst)
    ptr = _name("_bureau._tcp.local") + struct.pack("!HHIH", 12, 1, 120, len(ptr_rdata)) + ptr_rdata
    srv_rdata = struct.pack("!HHH", 0, 0, 80) + _name("bureau.local")
    srv = _name(inst) + struct.pack("!HHIH", 33, 0x8001, 120, len(srv_rdata)) + srv_rdata
    txt_rdata = b"\x07tls=443" + b"\x05x=yes" + b"\x04junk"
    txt = _name(inst) + struct.pack("!HHIH", 16, 0x8001, 120, len(txt_rdata)) + txt_rdata
    a = _name("bureau.local") + struct.pack("!HHIH", 1, 0x8001, 120, 4) + socket.inet_aton("192.168.1.42")
    boards = pairing.boards_from(pairing.parse_records(hdr + ptr + srv + txt + a))
    assert boards == [pairing.Board("Bureau", "bureau.local", 80, "192.168.1.42", tls_port=443)]


@pytest.mark.parametrize("value", ["", "0", "65536", "44x", "-1"])
def test_mdns_txt_nonsense_port_means_no_tls(value):
    assert pairing._port(value) == 0
