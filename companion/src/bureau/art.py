"""Album art for the board, sent as a binary WebSocket frame.

The board is too slow to decode a JPEG comfortably, so the companion does the
work: it crops the cover square, shrinks it, and sends raw pixels in the
screen's own colour format (RGB565). See "Binary frames" in PROTOCOL.md.

Needs Pillow: uv sync --extra art
"""

from __future__ import annotations

import io
import struct

ART_SIZE = 200               # pixels, square; fits the card on the Music tab
MAGIC = b"BA"                # "Bureau Art"
KIND_ART = 1
FORMAT_RGB565 = 1


def available() -> bool:
    try:
        import PIL  # noqa: F401
    except Exception:
        return False
    return True


def frame(width: int, height: int, pixels: bytes) -> bytes:
    """Header (magic, kind, format, width, height: little-endian) followed by the pixels."""
    return MAGIC + struct.pack("<BBHH", KIND_ART, FORMAT_RGB565, width, height) + pixels


def clear_frame() -> bytes:
    """Tells the board there is no cover for this track."""
    return frame(0, 0, b"")


def encode(image: bytes, size: int = ART_SIZE) -> bytes | None:
    """A JPEG/PNG/... cover -> a frame, or None if it can't be read."""
    try:
        from PIL import Image, ImageOps

        with Image.open(io.BytesIO(image)) as img:
            img = ImageOps.fit(img.convert("RGB"), (size, size))   # centre-crop to a square
            rgb = img.tobytes()   # r, g, b, r, g, b, ...
    except Exception:
        return None
    pixels = bytearray(size * size * 2)
    for i in range(size * size):
        r, g, b = rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]
        struct.pack_into("<H", pixels, i * 2, ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3))
    return frame(size, size, bytes(pixels))
