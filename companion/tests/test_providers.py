import pytest

from bureau import providers
from bureau.providers.base import NowPlaying


@pytest.mark.parametrize("platform,name", [("win32", "windows"), ("darwin", "macos"), ("linux", "linux")])
def test_picks_providers_per_os(platform, name):
    # Loading another OS's providers must not crash: OS-only calls happen
    # lazily, and missing optional packages just drop capabilities.
    p = providers.load(platform)
    assert p.os_name == name
    assert {"stats.cpu", "stats.ram", "shortcuts"} <= p.capabilities


def test_real_stats_shape():
    p = providers.load()
    data = {}
    for sp in p.stats:
        if sp.capabilities:
            data.update(sp.read())
    assert 0 <= data["cpu"]["load"] <= 100
    assert data["ram"]["total_mb"] > 0
    assert data["ram"]["used_mb"] <= data["ram"]["total_mb"]


def test_now_playing_payload():
    assert NowPlaying(playing=False).to_payload() == {"playing": False}
    np = NowPlaying(playing=True, title="Song", artist=None, app="Spotify")
    assert np.to_payload() == {"playing": True, "title": "Song", "app": "Spotify"}
