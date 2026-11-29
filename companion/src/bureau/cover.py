"""The album cover the board is showing: which track it belongs to, how big this board
takes it over this link, and when a cover that failed to load is tried again.

The media feed asks `frame()` once a round with the now-playing payload; `begin()` and
`signal()` tell it about the board. The pixel work is art.py's.
"""

from __future__ import annotations

import asyncio
import logging
import time
from typing import Any, Awaitable, Callable

from . import art

log = logging.getLogger(__name__)

ART_RETRIES = 2          # more tries for a cover that failed to load...
ART_RETRY_S = 10.0       # ...at least this far apart
ART_TIMEOUT_S = 12.0
WEAK_RSSI_DBM = -67      # below this, send small album art...
STRONG_RSSI_DBM = -62    # ...until the board's signal is back above this


class Cover:
    def __init__(self, artwork: Callable[[], Awaitable[bytes | None]],
                 clock: Callable[[], float] = time.monotonic) -> None:
        """`artwork` gives the current track's cover as an image file, or None."""
        self._artwork, self._clock = artwork, clock
        self.accent: str | None = None       # the accent colour of the cover the board has
        self.size = art.ART_SIZE             # what is sent now (smaller while the board's Wi-Fi is weak)
        self._board_size = art.ART_SIZE      # what this board takes (its `welcome` art_max)
        self._rssi: int | None = None        # the board's last reported signal, if it gave one
        self._track: tuple | None = None     # the track whose cover the board has
        self._tries = 0                      # failed loads for that track
        self._retry_at = 0.0

    def begin(self, art_max: Any) -> None:
        """A new session: the board has no cover yet, and its `welcome` says what size it takes
        (`art_max`; None when it didn't say)."""
        self._track = None
        self.accent = None
        # Covers at the Music page's size if the board says it takes them, else the old size.
        self._board_size = art.size_for(art_max)
        weak = self._rssi is not None and self._rssi < WEAK_RSSI_DBM
        self.size = art.ART_SIZE if weak else self._board_size

    def signal(self, rssi: Any) -> None:
        """The board's Wi-Fi strength (its `diag`). Smaller covers while it is weak: 248 KB frames
        over a poor link stalled the board's web server long enough to drop the connection
        (seen at -72 dBm)."""
        if not isinstance(rssi, int) or isinstance(rssi, bool):
            self._rssi = None
            return
        self._rssi = rssi
        if rssi < WEAK_RSSI_DBM and self.size > art.ART_SIZE:
            log.info("board Wi-Fi is weak (%d dBm): sending smaller album art", rssi)
            self.size = art.ART_SIZE
        elif rssi >= STRONG_RSSI_DBM and self.size < self._board_size:
            log.info("board Wi-Fi is good again (%d dBm): full-size album art", rssi)
            self.size = self._board_size

    async def frame(self, payload: dict[str, Any]) -> bytes | None:
        """The cover to send when the track changes; None when the board already has it.

        Also works out the cover's accent colour (`accent`) from the same decode.
        """
        track = (payload.get("title"), payload.get("artist"))
        retry = False
        if track == self._track:
            # The cover failed to load: a few more tries for this track, spaced out.
            if not (0 < self._tries <= ART_RETRIES and self._clock() >= self._retry_at):
                return None
            retry = True
        else:
            self._tries = 0
        self._track = track
        if not retry:
            self.accent = None
        image = None
        if payload.get("title"):
            try:
                image = await asyncio.wait_for(self._artwork(), ART_TIMEOUT_S)
            except Exception as e:
                log.debug("cover unavailable: %s", e)
        encoded = None
        if image:
            try:
                encoded, self.accent = await asyncio.wait_for(
                    asyncio.to_thread(art.process, image, self.size), ART_TIMEOUT_S)
            except Exception as e:
                log.debug("cover decode failed: %s", e)
        if encoded:
            self._tries = 0
            return encoded
        if payload.get("title") and self._tries <= ART_RETRIES:
            self._tries += 1
            self._retry_at = self._clock() + ART_RETRY_S
        # The board already shows the blank cover on a retry: do not resend it.
        return None if retry else art.clear_frame()
