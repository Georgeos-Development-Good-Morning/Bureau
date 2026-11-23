"""A fake board for developing without hardware.

    uv run bureau-mock-board --token dev
    BUREAU_TOKEN=dev uv run bureau --host localhost --port 8765

It speaks the same protocol as the firmware: checks `hello`, replies
`welcome`, prints everything it receives, and can send fake taps.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import time

import websockets

from bureau import protocol
from bureau.protocol import Message


class MockBoard:
    def __init__(self, token: str, tap_every: float = 0, quiet: bool = False) -> None:
        self.token = token
        self.tap_every = tap_every
        self.quiet = quiet
        self.received: list[Message] = []
        self.binary: list[bytes] = []
        self.hello: Message | None = None

    def log(self, *a) -> None:
        if not self.quiet:
            print(time.strftime("%H:%M:%S"), *a, flush=True)

    async def handler(self, ws) -> None:
        try:
            first = protocol.decode(await ws.recv())
        except Exception as e:
            self.log("bad first message:", e)
            return
        if first.type != "hello":
            await ws.send(Message("error", {"code": "hello_required"}).encode())
            return
        if first.v != protocol.VERSION:
            await ws.send(Message("error", {"code": "bad_version"}).encode())
            return
        if first.data.get("token") != self.token:
            await ws.send(Message("error", {"code": "bad_token", "message": "token mismatch"}).encode())
            self.log("rejected: bad token")
            return

        self.hello = first
        c = first.data.get("companion", {})
        self.log(f"hello from {c.get('name')} {c.get('version')} on {c.get('os')}")
        self.log("capabilities:", ", ".join(first.data.get("capabilities", [])))
        await ws.send(Message("welcome", {"firmware": "mock", "screen": {"w": 800, "h": 480}}).encode())

        tapper = asyncio.create_task(self._tap(ws)) if self.tap_every else None
        try:
            async for raw in ws:
                if isinstance(raw, bytes):   # a binary frame: album art
                    self.binary.append(raw)
                    self.log(f"binary  {len(raw)} bytes, starts {raw[:8].hex()}")
                    continue
                msg = protocol.decode(raw)
                self.received.append(msg)
                self.log(f"{msg.type:7s}", json.dumps(msg.data, ensure_ascii=False))
        except websockets.ConnectionClosed:
            pass
        finally:
            if tapper:
                tapper.cancel()
            self.log("companion disconnected")

    async def _tap(self, ws) -> None:
        while True:
            await asyncio.sleep(self.tap_every)
            self.log("-> fake tap: media play_pause")
            await ws.send(Message("action", {"kind": "media", "id": "play_pause"}).encode())


def main() -> None:
    ap = argparse.ArgumentParser(description="Fake Bureau board for testing")
    ap.add_argument("--port", type=int, default=8765)
    ap.add_argument("--token", default="dev")
    ap.add_argument("--tap-every", type=float, default=0, help="send a fake media tap every N seconds")
    args = ap.parse_args()

    async def serve() -> None:
        board = MockBoard(args.token, args.tap_every)
        async with websockets.serve(board.handler, "0.0.0.0", args.port):
            print(f"mock board on ws://localhost:{args.port}/ws  (token: {args.token})")
            await asyncio.Future()

    try:
        asyncio.run(serve())
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
