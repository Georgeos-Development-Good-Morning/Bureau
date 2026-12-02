"""How the companion reaches the board: straight over the LAN, and with enough patience
for a slow name lookup."""

import asyncio
import http.server
import socket
import threading

import pytest
import websockets

from bureau.board import BoardLink
from bureau import app, ota, pairing, providers
from bureau.app import Companion
from bureau.config import Config
from bureau.tools.mock_board import MockBoard


class Proxy:
    """A proxy set for the whole system (a work laptop, a debugging tool left running). It
    lets nothing through and keeps what reached it."""

    def __init__(self) -> None:
        self.heard = b""
        self._sock = socket.socket()
        self._sock.bind(("127.0.0.1", 0))
        self._sock.listen()
        self.url = f"http://127.0.0.1:{self._sock.getsockname()[1]}"
        threading.Thread(target=self._serve, daemon=True).start()

    def _serve(self) -> None:
        while True:
            try:
                conn, _ = self._sock.accept()
            except OSError:
                return
            with conn:
                conn.settimeout(1)
                try:
                    while chunk := conn.recv(65536):
                        self.heard += chunk
                        if b"\r\n\r\n" in self.heard:
                            conn.sendall(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                            break
                except OSError:
                    pass

    def close(self) -> None:
        self._sock.close()


@pytest.fixture
def system_proxy(monkeypatch):
    proxy = Proxy()
    for name in ("http_proxy", "https_proxy", "all_proxy"):
        monkeypatch.setenv(name, proxy.url)
        monkeypatch.setenv(name.upper(), proxy.url)
    for name in ("no_proxy", "NO_PROXY"):
        monkeypatch.delenv(name, raising=False)
    yield proxy
    proxy.close()


async def _serve(board):
    server = await websockets.serve(board.handler, "127.0.0.1", 0)
    return server, server.sockets[0].getsockname()[1]


# ---- never through a proxy ----------------------------------------------------------------------
# The board is on the LAN, and `hello`, `pair` and the update's header carry its token in
# clear: none of them may be handed to whatever proxy the computer is set up with.

async def test_sign_in_goes_straight_to_the_board(system_proxy):
    board = MockBoard("secret", quiet=True)
    server, port = await _serve(board)
    task = asyncio.create_task(Companion(Config(host="127.0.0.1", port=port, token="secret"),
                                         providers.load()).run(once=True))
    try:
        for _ in range(40):
            if board.hello is not None or system_proxy.heard:
                break
            await asyncio.sleep(0.05)
    finally:
        task.cancel()
        server.close()
    assert system_proxy.heard == b""
    assert board.hello is not None and board.hello.data["token"] == "secret"


async def test_pairing_goes_straight_to_the_board(system_proxy):
    board = MockBoard("old-token", quiet=True)
    board.pair_code = "482913"
    server, port = await _serve(board)
    try:
        token = await pairing.request_token(BoardLink("127.0.0.1", port), "482913", "laptop", "0.1.0", "linux", timeout=3)
    finally:
        server.close()
    assert system_proxy.heard == b""
    assert board.token == token


def test_firmware_upload_goes_straight_to_the_board(system_proxy, tmp_path):
    got = {}

    class Board(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_POST(self):
            got["size"] = len(self.rfile.read(int(self.headers.get("Content-Length", 0))))
            if self.path == "/update/request":      # a board from before updates asked: no such page
                self.send_response(404)
                self.end_headers()
                return
            got["token"] = self.headers.get("X-Bureau-Token")
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"updated, restarting")

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Board)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    image = tmp_path / "bureau.bin"
    image.write_bytes(bytes([0xE9]) + b"x" * 5000)
    try:
        sent = ota.send_update(BoardLink("127.0.0.1", server.server_address[1], token="secret"), str(image))
    finally:
        server.shutdown()
    assert system_proxy.heard == b""       # not the token, not the image
    assert sent and got == {"size": 5001, "token": "secret"}


# ---- a slow name lookup -------------------------------------------------------------------------
SLOWEST_LOOKUP_SEEN_S = 5.6     # the first lookup of bureau.local after a start, on a Windows PC


async def test_a_slow_first_lookup_of_the_board_name_still_signs_in(monkeypatch):
    """With 5 s for lookup and connection together, every start lost its first try to that
    lookup. Run at a tenth of real time: the lookup and the limit are both scaled."""
    scale = 0.1
    board = MockBoard("secret", quiet=True)
    server, port = await _serve(board)

    async def slow_lookup(self, host, port, **kwargs):
        await asyncio.sleep(SLOWEST_LOOKUP_SEEN_S * scale)
        return [(socket.AF_INET, socket.SOCK_STREAM, socket.IPPROTO_TCP, "", ("127.0.0.1", port))]

    monkeypatch.setattr(asyncio.BaseEventLoop, "getaddrinfo", slow_lookup)
    monkeypatch.setattr(app, "CONNECT_TIMEOUT_S", app.CONNECT_TIMEOUT_S * scale)
    task = asyncio.create_task(Companion(Config(host="bureau.local", port=port, token="secret"),
                                         providers.load()).run(once=True))
    try:
        for _ in range(60):
            if board.hello is not None or task.done():
                break
            await asyncio.sleep(0.05)
    finally:
        task.cancel()
        server.close()
    assert board.hello is not None      # on the first try: `once` makes no second one
