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
