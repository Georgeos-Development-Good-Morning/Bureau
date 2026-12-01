"""Releases of a private repository: with the GitHub token, both updaters read release files
through the API; the token goes to api.github.com only. No network."""

from pathlib import Path

from bureau import selfupdate, updates

API_ASSET = "https://api.github.com/repos/o/r/releases/assets/7"
API_SHA = "https://api.github.com/repos/o/r/releases/assets/8"
PUBLIC = "https://github.com/o/r/releases/download/v1.2.3/bureau.bin"
PUBLIC_SHA = PUBLIC + ".sha256"
IMAGE = bytes([0xE9]) + b"\0" * 63


def release(**extra):
    return {"tag_name": "v1.2.3", "assets": [
        {"name": "bureau.bin", "browser_download_url": PUBLIC, "url": API_ASSET, "size": len(IMAGE)},
        {"name": "bureau.bin.sha256", "browser_download_url": PUBLIC_SHA, "url": API_SHA},
    ], **extra}


class Recorder:
    def __init__(self, replies):
        self.replies, self.calls = replies, []

    def __call__(self, url, headers=None, **kw):
        self.calls.append((url, dict(headers or {})))
        return self.replies[url]


def test_firmware_release_keeps_the_api_addresses():
    rel = updates.parse_release(release())
    assert rel.api_url == API_ASSET and rel.sha_api_url == API_SHA


def test_api_address_must_be_api_github_com():
    bad = release()
    bad["assets"][0]["url"] = "https://evil.example/assets/7"
    assert updates.parse_release(bad).api_url == ""


def test_firmware_download_with_token_goes_through_the_api():
    rel = updates.parse_release(release())
    get = Recorder({API_ASSET: IMAGE})
    assert updates.download(rel, get, token="tok") == IMAGE
    url, headers = get.calls[0]
    assert url == API_ASSET
    assert headers == {"Accept": "application/octet-stream", "Authorization": "Bearer tok"}


def test_firmware_download_without_token_uses_the_public_link():
    rel = updates.parse_release(release())
    get = Recorder({PUBLIC: IMAGE})
    assert updates.download(rel, get) == IMAGE
    assert get.calls == [(PUBLIC, {})]


def test_firmware_checksum_file_read_through_the_api_with_token():
    import json
    sha = __import__("hashlib").sha256(IMAGE).hexdigest()
    get = Recorder({f"{updates.API}/repos/o/r/releases/latest": json.dumps(release()).encode(),
                    API_SHA: f"{sha}  bureau.bin".encode()})
    rel = updates.fetch_latest("o/r", token="tok", get=get)
    assert rel.sha256 == sha
    assert get.calls[1] == (API_SHA, {"Accept": "application/octet-stream", "Authorization": "Bearer tok"})


def test_selfupdate_token_only_for_the_api(monkeypatch):
    monkeypatch.setattr(selfupdate, "_github_token", lambda: "tok")
    assert selfupdate._auth("https://api.github.com/repos/o/r/releases/latest") == {"Authorization": "Bearer tok"}
    for other in ("https://github.com/o/r/releases/download/v1/x.exe",
                  "https://objects.githubusercontent.com/x", "https://evil.example/"):
        assert selfupdate._auth(other) == {}


def test_selfupdate_no_token_no_header(monkeypatch):
    monkeypatch.setattr(selfupdate, "_github_token", lambda: "")
    assert selfupdate._auth("https://api.github.com/repos/o/r/releases/latest") == {}


def installer_release():
    return {"tag_name": "v9.0.0", "html_url": "https://github.com/o/r/releases/tag/v9.0.0", "assets": [
        {"name": "Bureau-Setup-9.0.0.exe", "browser_download_url": "https://github.com/o/r/releases/download/v9.0.0/Bureau-Setup-9.0.0.exe",
         "url": "https://api.github.com/repos/o/r/releases/assets/9"}]}


def test_selfupdate_offer_carries_the_api_address():
    import json
    offer = selfupdate.latest(lambda url: json.dumps(installer_release()).encode(), repo="o/r")
    assert offer is not None and offer.api_url == "https://api.github.com/repos/o/r/releases/assets/9"


def test_selfupdate_install_downloads_through_the_api_with_token(monkeypatch, tmp_path):
    import json
    offer = selfupdate.latest(lambda url: json.dumps(installer_release()).encode(), repo="o/r")
    monkeypatch.setattr(selfupdate, "can_self_update", lambda: True)
    got = []
    for token, want in (("tok", offer.api_url), ("", offer.asset_url)):
        monkeypatch.setattr(selfupdate, "_github_token", lambda t=token: t)
        selfupdate.install(offer, download=lambda url, dest: (got.append(url), Path(dest).write_bytes(b"x")),
                           popen=lambda *a, **k: None, tmp_dir=tmp_path)
        assert got[-1] == want


def test_guard_drops_the_token_on_a_cross_host_redirect():
    import urllib.request
    req = urllib.request.Request(API_ASSET, headers={"Authorization": "Bearer tok"})
    new = updates._Guard().redirect_request(req, None, 302, "Found", {},
                                            "https://objects.githubusercontent.com/github-production-release-asset/7")
    assert new is not None
    assert "Authorization" not in new.headers and "Authorization" not in new.unredirected_hdrs
