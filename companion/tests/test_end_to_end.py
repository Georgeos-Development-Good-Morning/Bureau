"""Runs the real companion against the mock board over a real socket."""

import asyncio

import pytest
import websockets

from bureau import providers
from bureau.app import AuthError, Companion
from bureau.config import Config
from bureau.protocol import Message
from bureau.providers.base import Shortcut, ShortcutRunner
from bureau.tools.mock_board import MockBoard


class RecordingShortcuts(ShortcutRunner):
    def __init__(self):
        self.ran = []

    @property
    def capabilities(self):
        return {"shortcuts"}

    def run(self, s):
        self.ran.append(s.id)


async def _serve(board):
    server = await websockets.serve(board.handler, "127.0.0.1", 0)
    port = server.sockets[0].getsockname()[1]
    return server, port


async def test_companion_streams_stats():
    board = MockBoard("secret", quiet=True)
    server, port = await _serve(board)
    cfg = Config(host="127.0.0.1", port=port, token="secret",
                 shortcuts=[Shortcut("gh", "GitHub", "url", "https://github.com")])
    task = asyncio.create_task(Companion(cfg, providers.load()).run(once=True))
    await asyncio.sleep(2.5)
    task.cancel()
    server.close()

    assert board.hello is not None
    assert "stats.cpu" in board.hello.data["capabilities"]
    types = [m.type for m in board.received]
    assert types[0] == "config"
    assert types.count("stats") >= 2
    assert board.received[0].data["shortcuts"][0]["id"] == "gh"


async def test_bad_token_is_reported():
    board = MockBoard("right", quiet=True)
    server, port = await _serve(board)
    cfg = Config(host="127.0.0.1", port=port, token="wrong")
    with pytest.raises(AuthError):
        await asyncio.wait_for(Companion(cfg, providers.load()).run(once=True), 5)
    server.close()


async def test_shortcut_action_runs():
    p = providers.load()
    rec = RecordingShortcuts()
    p.shortcuts = rec
    cfg = Config(shortcuts=[Shortcut("vscode", "VS Code", "app", "code")])
    c = Companion(cfg, p)
    await c.handle(Message("action", {"kind": "shortcut", "id": "vscode"}))
    await c.handle(Message("action", {"kind": "shortcut", "id": "missing"}))
    assert rec.ran == ["vscode"]


async def test_two_companions_take_turns_instead_of_fighting(monkeypatch, caplog):
    # Autostart plus one started by hand: the newer one keeps the board, the older one
    # is told, waits without kicking it off, and takes the board back once it stops.
    from bureau import app
    monkeypatch.setattr(app, "BUSY_RETRY_S", 0.3)
    caplog.set_level("INFO", logger="bureau.app")
    board = MockBoard("secret", quiet=True)
    server, port = await _serve(board)
    cfg = Config(host="127.0.0.1", port=port, token="secret")

    first = Companion(cfg, providers.load())
    t1 = asyncio.create_task(first.run())
    await asyncio.sleep(1.5)
    second = Companion(cfg, providers.load())
    t2 = asyncio.create_task(second.run())
    await asyncio.sleep(3.0)

    assert board.turned_away[0] == "replaced"
    assert board.turned_away.count("replaced") == 1                  # no ping-pong
    assert board.turned_away.count("busy") >= 3                      # the first keeps asking, politely
    assert first._yielding is not None and second._yielding is None
    assert any("took over the board" in r.getMessage() for r in caplog.records)
    assert not any("connection lost" in r.getMessage() for r in caplog.records)

    t2.cancel()                                                      # the one started by hand stops
    await asyncio.sleep(7.0)                                         # the board waits 5 s of silence
    assert first._yielding is None and board.ws is not None
    assert any("has the board again" in r.getMessage() for r in caplog.records)
    t1.cancel()
    server.close()


async def test_once_fails_when_another_companion_has_the_board(monkeypatch):
    # `run(once=True)` must not report success when the board turned it away.
    from bureau import app
    monkeypatch.setattr(app, "BUSY_RETRY_S", 0.3)
    board = MockBoard("secret", quiet=True)
    server, port = await _serve(board)
    cfg = Config(host="127.0.0.1", port=port, token="secret")
    holder = asyncio.create_task(Companion(cfg, providers.load()).run())
    await asyncio.sleep(1.5)
    waiting = Companion(cfg, providers.load())
    waiting._yielding = app.BoardBusy("replaced", "")         # as if it had just been replaced
    with pytest.raises(app.BoardBusy):
        await asyncio.wait_for(waiting.run(once=True), 5)
    assert board.turned_away == ["busy"]
    holder.cancel()
    server.close()


def test_auth_error_ends_yielding(monkeypatch):
    # Replaced, then the board refuses the token (re-paired): stop asking to wait.
    import contextlib
    from bureau import app

    @contextlib.asynccontextmanager
    async def connect(*a, **k):
        yield None

    async def refuse(ws):
        raise app.AuthError("bad_token: ")

    monkeypatch.setattr(app.websockets, "connect", connect)
    c = Companion(Config(host="127.0.0.1", port=1, token="t"), providers.load())
    c._yielding = app.BoardBusy("replaced", "X")
    monkeypatch.setattr(c, "session", refuse)
    with pytest.raises(app.AuthError):
        asyncio.run(c.run(once=True))
    assert c._yielding is None


def test_album_art_shrinks_while_the_board_signal_is_weak(tmp_path, monkeypatch):
    from bureau import app, art
    c = Companion(Config(host="127.0.0.1", port=1, token="t"), providers.load())
    monkeypatch.setattr(c, "diag_path", lambda: tmp_path / "board-diag.json")
    c._art_size = c._art_size_board = art.ART_SIZE_LARGE        # a board that takes 352
    c.on_diag({"rssi": -72})
    assert c._art_size == art.ART_SIZE
    c.on_diag({"rssi": -65})                                    # in between: stays small
    assert c._art_size == art.ART_SIZE
    c.on_diag({"rssi": -55})
    assert c._art_size == art.ART_SIZE_LARGE
    c.on_diag({"rssi": -66})                                    # in between: stays large
    assert c._art_size == art.ART_SIZE_LARGE
    c._art_size = c._art_size_board = art.ART_SIZE              # an older board: never above its size
    c.on_diag({"rssi": -40})
    assert c._art_size == art.ART_SIZE
