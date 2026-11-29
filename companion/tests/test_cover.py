"""The album cover the board has (cover.py), through Cover's interface: no Companion, no waiting."""

import io

from bureau import art
from bureau.cover import ART_RETRY_S, Cover

TRACK = {"title": "Song", "artist": "Band"}


def png(color, size=(64, 64)):
    from PIL import Image

    buf = io.BytesIO()
    Image.new("RGB", size, color).save(buf, "PNG")
    return buf.getvalue()


class Artwork:
    """The player's cover for the current track: an image file, None, or an error."""

    def __init__(self, image=None, fail=None):
        self.image, self.fail, self.calls = image, fail, 0

    async def __call__(self):
        self.calls += 1
        if self.fail:
            raise self.fail
        return self.image


class Clock:
    def __init__(self):
        self.t = 1000.0

    def __call__(self):
        return self.t


def size_of(frame):
    """The side of a square cover frame, from its length (8-byte header, 2 bytes a pixel)."""
    return int(((len(frame) - 8) // 2) ** 0.5)


# ---- once per track ------------------------------------------------------------------------

async def test_a_cover_is_sent_once_per_track():
    artwork = Artwork(png((0, 0, 255)))
    cover = Cover(artwork)
    first = await cover.frame(TRACK)
    assert first[:2] == b"BA" and len(first) == 8 + 200 * 200 * 2
    assert await cover.frame(TRACK) is None                                  # same track: nothing
    artwork.image = None
    assert await cover.frame({"title": "Other", "artist": "Band"}) == art.clear_frame()
    assert await cover.frame({"playing": False}) == art.clear_frame()       # stopped
    assert artwork.calls == 2                                                # nothing playing: not asked


async def test_the_accent_belongs_to_the_cover_the_board_has():
    artwork = Artwork(png((29, 185, 84)))
    cover = Cover(artwork)
    assert cover.accent is None
    await cover.frame(TRACK)
    assert cover.accent == "#1EBF57"
    await cover.frame(TRACK)
    assert cover.accent == "#1EBF57"                                         # kept while the track plays
    artwork.image = png((128, 128, 128))
    await cover.frame({"title": "Grey", "artist": "Band"})
    assert cover.accent is None                                              # a grey cover has none


# ---- a cover that fails to load --------------------------------------------------------------

async def test_a_failed_cover_is_retried_a_bounded_number_of_times():
    artwork, clock = Artwork(fail=OSError("not yet")), Clock()
    cover = Cover(artwork, clock)
    assert await cover.frame(TRACK) == art.clear_frame()     # failed: blank for now
    assert await cover.frame(TRACK) is None                  # too soon to try again
    clock.t += ART_RETRY_S - 0.5
    assert await cover.frame(TRACK) is None and artwork.calls == 1
    for expected in (2, 3):                                  # two more tries, spaced out
        clock.t += ART_RETRY_S
        assert await cover.frame(TRACK) is None              # still failing: the board keeps the blank cover
        assert artwork.calls == expected
    clock.t += ART_RETRY_S
    assert await cover.frame(TRACK) is None and artwork.calls == 3          # then it stops


async def test_a_retry_that_works_is_sent():
    artwork, clock = Artwork(fail=OSError("not yet")), Clock()
    cover = Cover(artwork, clock)
    await cover.frame(TRACK)
    artwork.fail, artwork.image = None, png((0, 0, 255))
    clock.t += ART_RETRY_S
    frame = await cover.frame(TRACK)
    assert frame[:2] == b"BA" and cover.accent
    clock.t += ART_RETRY_S
    assert await cover.frame(TRACK) is None and artwork.calls == 2          # the board has it now


async def test_a_new_track_starts_its_retries_afresh():
    artwork, clock = Artwork(fail=OSError("not yet")), Clock()
    cover = Cover(artwork, clock)
    for _ in range(4):
        await cover.frame(TRACK)
        clock.t += ART_RETRY_S
    assert artwork.calls == 3                                # this track is given up on
    assert await cover.frame({"title": "Next", "artist": "Band"}) == art.clear_frame()
    clock.t += ART_RETRY_S
    await cover.frame({"title": "Next", "artist": "Band"})
    assert artwork.calls == 5


# ---- the board: its size, its signal, a new session --------------------------------------------

async def test_a_new_session_sends_the_cover_again_at_the_boards_size():
    cover = Cover(Artwork(png((0, 0, 255), (600, 400))))
    cover.begin(None)                                        # an older board doesn't say: the old size
    assert size_of(await cover.frame(TRACK)) == art.ART_SIZE
    assert await cover.frame(TRACK) is None
    cover.begin(art.ART_SIZE_LARGE)                          # reconnected: the board has nothing
    assert cover.accent is None
    assert size_of(await cover.frame(TRACK)) == art.ART_SIZE_LARGE
    cover.begin(100)                                         # never below the old size
    assert size_of(await cover.frame(TRACK)) == art.ART_SIZE


def test_covers_shrink_while_the_board_signal_is_weak():
    cover = Cover(Artwork())
    cover.begin(art.ART_SIZE_LARGE)                          # a board that takes 352
    assert cover.size == art.ART_SIZE_LARGE
    cover.signal(-72)
    assert cover.size == art.ART_SIZE
    cover.signal(-65)                                        # in between: stays small
    assert cover.size == art.ART_SIZE
    cover.signal(-55)
    assert cover.size == art.ART_SIZE_LARGE
    cover.signal(-66)                                        # in between: stays large
    assert cover.size == art.ART_SIZE_LARGE
    for junk in (None, "strong", True, -60.5):               # not a signal reading: nothing changes
        cover.signal(junk)
        assert cover.size == art.ART_SIZE_LARGE
    cover.begin(None)                                        # an older board: never above its size
    cover.signal(-40)
    assert cover.size == art.ART_SIZE


def test_a_session_that_begins_on_a_weak_link_starts_small():
    cover = Cover(Artwork())
    cover.signal(-72)
    cover.begin(art.ART_SIZE_LARGE)
    assert cover.size == art.ART_SIZE
    cover.signal(-66)                                        # not weak any more, not yet strong...
    cover.begin(art.ART_SIZE_LARGE)
    assert cover.size == art.ART_SIZE_LARGE                  # ...a new session takes the board's size
    cover.signal(-72)
    cover.signal(None)                                       # the last report had no signal in it
    cover.begin(art.ART_SIZE_LARGE)
    assert cover.size == art.ART_SIZE_LARGE
