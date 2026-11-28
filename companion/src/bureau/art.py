"""Album art for the board, sent as a binary WebSocket frame, and its accent colour.

The board is too slow to decode a JPEG comfortably, so the companion does the
work: it crops the cover square, shrinks it, and sends raw pixels in the
screen's own colour format (RGB565). See "Binary frames" in PROTOCOL.md.

It also picks one vivid colour from the cover (`accent` in the `media`
message) so the board can tint the Music tab without looking at pixels itself.

Needs Pillow: uv sync --extra art
"""

from __future__ import annotations

import colorsys
import io
import struct

ART_SIZE = 200               # pixels, square: for boards that don't say how big they take
ART_SIZE_LARGE = 352         # the Music page's artwork size, sent when the board's `art_max` allows it
MAGIC = b"BA"                # "Bureau Art"
KIND_ART = 1
FORMAT_RGB565 = 1
MAX_PIXELS = 25_000_000      # 5000 x 5000; real covers are far smaller
MAX_COVER_BYTES = 16 << 20   # a cover file bigger than this is not read at all
# Decoders a cover may go through. Not every format Pillow knows (EPS hands the bytes to
# Ghostscript, and the rarer decoders are the likelier to have bugs).
COVER_FORMATS = ("JPEG", "PNG", "WEBP", "GIF", "BMP", "TIFF")

# Accent colour. The board's background is near-black (#121212 is the reference).
ACCENT_SAMPLE = 48           # the cover is shrunk to this many pixels a side first: cheap
ACCENT_MIN_SAT = 0.35        # a pixel this grey or greyer doesn't count (HSV saturation, 0-1)
ACCENT_MIN_VAL = 0.20        # nor one this dark (HSV value, 0-1)
ACCENT_MIN_SHARE = 0.03      # the chosen hue must cover at least 3% of the cover
ACCENT_HUE_BINS = 24         # 15° wide
ACCENT_BACKGROUND = (0x12, 0x12, 0x12)
ACCENT_MIN_CONTRAST = 3.0    # WCAG ratio against the background (the bar for UI accents)
ACCENT_FINAL_MIN_SAT = 0.30  # after brightening, it must still read as a colour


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


def size_for(art_max: object) -> int:
    """The cover size to send to a board whose `welcome` said `art_max` (None: it didn't)."""
    if isinstance(art_max, int) and not isinstance(art_max, bool) and art_max >= ART_SIZE_LARGE:
        return ART_SIZE_LARGE
    return ART_SIZE


def _rgb565(img, size: int) -> bytes:
    """RGB565 little-endian, done by Pillow a channel at a time (no Python loop per pixel).

    high byte = RRRRRGGG, low byte = GGGBBBBB. Each part is a lookup on one channel; the
    parts of a byte use different bits, so adding them (ImageChops.add) is an OR.
    """
    from PIL import Image, ImageChops

    r, g, b = img.split()
    high = ImageChops.add(r.point(lambda v: v & 0xF8), g.point(lambda v: v >> 5))
    low = ImageChops.add(g.point(lambda v: (v << 3) & 0xE0), b.point(lambda v: v >> 3))
    return frame(size, size, Image.merge("LA", (low, high)).tobytes())   # low, high per pixel


def _luminance(rgb: tuple[int, int, int]) -> float:
    def lin(c: int) -> float:
        c /= 255
        return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4
    r, g, b = rgb
    return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)


def contrast(a: tuple[int, int, int], b: tuple[int, int, int]) -> float:
    la, lb = sorted((_luminance(a), _luminance(b)), reverse=True)
    return (la + 0.05) / (lb + 0.05)


def pick_accent(pixels: list[tuple[int, int, int]]) -> tuple[int, int, int] | None:
    """The most prominent vivid hue in `pixels`, made bright enough for a dark UI; None if none."""
    if not pixels:
        return None
    weight = [0.0] * ACCENT_HUE_BINS
    sums = [[0.0, 0.0, 0.0] for _ in range(ACCENT_HUE_BINS)]
    counts = [0] * ACCENT_HUE_BINS
    for r, g, b in pixels:
        h, s, v = colorsys.rgb_to_hsv(r / 255, g / 255, b / 255)
        if s < ACCENT_MIN_SAT or v < ACCENT_MIN_VAL:
            continue
        i = int(h * ACCENT_HUE_BINS) % ACCENT_HUE_BINS
        w = s * v                       # vivid, bright pixels count for more than muddy ones
        weight[i] += w
        counts[i] += 1
        acc = sums[i]
        acc[0] += r * w
        acc[1] += g * w
        acc[2] += b * w
    best = max(range(ACCENT_HUE_BINS), key=lambda i: weight[i])
    if counts[best] < ACCENT_MIN_SHARE * len(pixels):
        return None
    w = weight[best]
    h, s, v = colorsys.rgb_to_hsv(*(c / w / 255 for c in sums[best]))
    # Bright and saturated enough to work as an accent: lift the value first,
    # then, if it's still too dark (deep blues are), mix in white a step at a time.
    s, v = max(s, 0.45), max(v, 0.75)
    rgb = tuple(round(c * 255) for c in colorsys.hsv_to_rgb(h, s, v))
    for _ in range(20):
        if contrast(rgb, ACCENT_BACKGROUND) >= ACCENT_MIN_CONTRAST:
            break
        rgb = tuple(round(c + (255 - c) * 0.1) for c in rgb)
    if contrast(rgb, ACCENT_BACKGROUND) < ACCENT_MIN_CONTRAST:
        return None
    if colorsys.rgb_to_hsv(*(c / 255 for c in rgb))[1] < ACCENT_FINAL_MIN_SAT:
        return None
    return rgb  # type: ignore[return-value]


def hex_colour(rgb: tuple[int, int, int]) -> str:
    return "#{:02X}{:02X}{:02X}".format(*rgb)


def process(image: bytes, size: int = ART_SIZE, want_frame: bool = True) -> tuple[bytes | None, str | None]:
    """A JPEG/PNG/... cover -> (frame or None, accent "#RRGGBB" or None). Decodes the image once."""
    try:
        from PIL import Image, ImageOps

        if len(image) > MAX_COVER_BYTES:
            return None, None
        with Image.open(io.BytesIO(image), formats=COVER_FORMATS) as img:
            if img.width * img.height > MAX_PIXELS:   # a "decompression bomb": don't decode it
                return None, None
            img.draft("RGB", (size, size))    # JPEG: decode at reduced scale, much faster
            square = ImageOps.fit(img.convert("RGB"), (size, size))   # centre-crop to a square
    except Exception:
        return None, None
    encoded = _rgb565(square, size) if want_frame else None
    try:
        small = square.resize((ACCENT_SAMPLE, ACCENT_SAMPLE), Image.Resampling.BOX)
        data = small.tobytes()
        rgb = pick_accent([(data[i], data[i + 1], data[i + 2]) for i in range(0, len(data), 3)])
    except Exception:
        rgb = None
    return encoded, (hex_colour(rgb) if rgb else None)


def encode(image: bytes, size: int = ART_SIZE) -> bytes | None:
    """A JPEG/PNG/... cover -> a frame, or None if it can't be read."""
    return process(image, size)[0]


def accent(image: bytes) -> str | None:
    """A cover's accent colour as "#RRGGBB", or None when it has no usable one."""
    return process(image, want_frame=False)[1]
