"""releases.py through its interface: a fake `get` for what GitHub answers and a fake opener for
the real guards (hosts, token, redirects). No network."""

from __future__ import annotations

import hashlib
import json
import urllib.error
import urllib.request

import pytest

from bureau import releases
from bureau.releases import NoRelease, ReleaseError

REPO = "o/r"
API_LIST = f"{releases.API}/repos/{REPO}/releases?per_page={releases.PER_PAGE}"
PUBLIC = "https://github.com/o/r/releases/download/v1.2.3/bureau.bin"
API_ASSET = "https://api.github.com/repos/o/r/releases/assets/7"
API_SHA = "https://api.github.com/repos/o/r/releases/assets/8"
PAYLOAD = b"\xe9" + b"\0" * 63
SHA = hashlib.sha256(PAYLOAD).hexdigest()


def want_bin(name: str) -> bool:
    return name == "bureau.bin"


def release_json(tag="v1.2.3", assets=None, body="", **extra):
    if assets is None:
        assets = [{"name": "bureau.bin", "size": len(PAYLOAD), "browser_download_url": PUBLIC, "url": API_ASSET}]
    return {"tag_name": tag, "assets": assets, "body": body, **extra}


class Fake:
    """A `get`: answers the API call with `api` (a list of releases, one release dict standing for
    a list of one, or an HTTP status), files from `files`."""

    def __init__(self, api, files=None):
        self.api, self.files, self.calls = api, files or {}, []

    def __call__(self, url, headers=None, **kw):
        self.calls.append((url, dict(headers or {}), kw))
        if url.startswith(f"{releases.API}/repos/") and "/releases?" in url:
            if isinstance(self.api, int):
                raise urllib.error.HTTPError(url, self.api, "x", {}, None)
            return json.dumps(self.api if isinstance(self.api, list) else [self.api]).encode()
        return self.files[url]


def latest(api, files=None, token="", **kw):
    return releases.latest(REPO, token, want_bin, Fake(api, files), **kw)


# ---- versions: one rule ------------------------------------------------------------------------

@pytest.mark.parametrize("text, key", [
    ("v1.2.3", (1, 2, 3, 1)), ("V1.2.3", (1, 2, 3, 1)), ("1.2", (1, 2, 0, 1)),
    ("1.2.3-rc1", (1, 2, 3, 0)), ("v0.2.1001+build5", (0, 2, 1001, 1)),
])
def test_parse_version_is_tolerant(text, key):
    assert releases.parse_version(text) == key


@pytest.mark.parametrize("text", ["1.2.3.4", "latest", "", None, "v1", "1.2.3-", "1.2.x"])
def test_parse_version_refuses_the_rest(text):
    assert releases.parse_version(text) is None


def test_newer_is_strict():
    assert releases.is_newer("v0.2.1001", "0.2.1000")
    assert releases.is_newer("v0.3", "0.2.99999")
    assert releases.is_newer("1.0.0", "0.9.99999")
    assert not releases.is_newer("v0.2.1000", "0.2.1000")      # the same
    assert not releases.is_newer("v0.2.999", "0.2.1000")       # older
    assert not releases.is_newer("v0.3", "0.3.5")              # a short tag is x.y.0
    assert not releases.is_newer("nightly", "0.1.0")           # unreadable
    assert not releases.is_newer("v0.3.1", None)


def test_a_pre_release_never_looks_newer_than_its_release():
    assert not releases.is_newer("1.2.3-rc1", "1.2.3")
    assert releases.is_newer("1.2.3", "1.2.3-rc1")
    assert not releases.is_newer("1.2.3-rc2", "1.2.3-rc1")
    assert not releases.is_newer("1.2.3", "1.2.3+build")        # build metadata is not a version
    assert releases.is_newer("1.2.4-rc1", "1.2.3")              # a later number is later


# ---- asking GitHub -------------------------------------------------------------------------------

def test_latest_reads_the_wanted_file():
    rel = latest(release_json(html_url="https://github.com/o/r/releases/tag/v1.2.3"))
    assert (rel.tag, rel.version, rel.name, rel.url, rel.size) == ("v1.2.3", "1.2.3", "bureau.bin", PUBLIC, len(PAYLOAD))
    assert rel.api_url == API_ASSET and rel.page.endswith("v1.2.3") and rel.sha256 is None


def test_no_release_and_nothing_to_offer_are_NoRelease():
    with pytest.raises(NoRelease, match="no releases yet"):
        latest(404)
    with pytest.raises(NoRelease, match="no releases yet"):
        latest([])
    with pytest.raises(NoRelease, match="no published release has firmware attached"):
        releases.latest(REPO, "", want_bin, Fake(release_json(assets=[{"name": "notes.txt"}])), want="firmware")
    for extra in ({"draft": True}, {"prerelease": True}):
        with pytest.raises(NoRelease, match="no published release"):
            latest(release_json(**extra))


def test_errors_are_ReleaseError():
    with pytest.raises(ReleaseError, match="500"):
        latest(500)
    with pytest.raises(ReleaseError, match="isn't a version"):
        latest(release_json(tag="nightly"))
    with pytest.raises(ReleaseError, match="isn't on GitHub"):
        latest(release_json(assets=[{"name": "bureau.bin", "browser_download_url": "https://evil.example/bureau.bin"}]))
    with pytest.raises(ReleaseError, match="owner/name"):
        releases.latest("not a repo", "", want_bin, Fake(release_json()))
    with pytest.raises(ReleaseError, match="wasn't JSON"):
        releases.latest(REPO, "", want_bin, lambda *a, **k: b"<html>")
    with pytest.raises(ReleaseError, match="wasn't a list of releases"):
        releases.latest(REPO, "", want_bin, lambda *a, **k: b"{}")


# ---- which release: firmware and companion share the repository ----------------------------------

def exe(tag):
    return {"name": f"Bureau-Setup-{tag.lstrip('v')}.exe", "browser_download_url": f"https://github.com/o/r/{tag}.exe"}


def binary(tag):
    return {"name": "bureau.bin", "browser_download_url": f"https://github.com/o/r/releases/download/{tag}/bureau.bin"}


def want_exe(name: str) -> bool:
    return name.endswith(".exe")


def test_a_newer_firmware_release_does_not_hide_the_companion_one():
    listing = [release_json("v0.2.1001", [binary("v0.2.1001")]), release_json("v0.1.5", [exe("v0.1.5")])]
    assert releases.latest(REPO, "", want_exe, Fake(listing)).tag == "v0.1.5"
    assert releases.latest(REPO, "", want_bin, Fake(listing)).tag == "v0.2.1001"


def test_a_newer_companion_release_does_not_hide_the_firmware_one():
    listing = [release_json("v0.3.0", [exe("v0.3.0")]), release_json("v0.2.1001", [binary("v0.2.1001")])]
    assert releases.latest(REPO, "", want_bin, Fake(listing)).tag == "v0.2.1001"
    assert releases.latest(REPO, "", want_exe, Fake(listing)).tag == "v0.3.0"


def test_drafts_and_pre_releases_are_passed_over():
    listing = [release_json("v0.4.0", [binary("v0.4.0")], draft=True),
               release_json("v0.3.0-rc1", [binary("v0.3.0-rc1")], prerelease=True),
               release_json("v0.2.0", [binary("v0.2.0")])]
    assert releases.latest(REPO, "", want_bin, Fake(listing)).tag == "v0.2.0"


def test_the_highest_version_wins_whatever_the_list_order():
    listing = [release_json("v0.2.0", [binary("v0.2.0")]), release_json("v0.2.1", [binary("v0.2.1")]),
               release_json("v0.1.9", [binary("v0.1.9")])]
    assert releases.latest(REPO, "", want_bin, Fake(listing)).tag == "v0.2.1"


def test_a_stray_tag_does_not_hide_a_good_release():
    listing = [release_json("nightly", [binary("nightly")]), release_json("v0.2.0", [binary("v0.2.0")]), "junk"]
    assert releases.latest(REPO, "", want_bin, Fake(listing)).tag == "v0.2.0"


def test_nothing_with_the_file_is_NoRelease():
    listing = [release_json("v0.3.0", [exe("v0.3.0")]), release_json("v0.4.0", [binary("v0.4.0")], draft=True)]
    with pytest.raises(NoRelease, match="no published release has bureau.bin attached"):
        releases.latest(REPO, "", want_bin, Fake(listing), want="bureau.bin")


def test_the_repo_and_token_go_to_the_api_only_when_there_is_one():
    f = Fake(release_json())
    releases.latest("someone/else", "ghp_secret", want_bin, f)
    url, headers, kw = f.calls[0]
    assert url == "https://api.github.com/repos/someone/else/releases?per_page=30"
    assert kw["max_bytes"] == releases.MAX_LIST_BYTES
    assert headers["Authorization"] == "Bearer ghp_secret"
    f = Fake(release_json())
    releases.latest(REPO, "", want_bin, f)
    assert "Authorization" not in f.calls[0][1]


def test_the_api_address_must_be_api_github_com():
    bad = release_json()
    bad["assets"][0]["url"] = "https://evil.example/assets/7"
    assert latest(bad).api_url == ""


def test_the_first_matching_file_is_taken():
    assets = [{"name": "Bureau-Setup-1.exe", "browser_download_url": "https://github.com/o/r/a.exe"},
              {"name": "Bureau-Setup-2.exe", "browser_download_url": "https://github.com/o/r/b.exe"}]
    rel = releases.latest(REPO, "", lambda n: n.endswith(".exe"), Fake(release_json(assets=assets)))
    assert rel.name == "Bureau-Setup-1.exe"


# ---- checksums: one rule -------------------------------------------------------------------------

def test_sha_from_digest():
    a = release_json(assets=[{"name": "bureau.bin", "browser_download_url": PUBLIC, "digest": f"sha256:{SHA.upper()}"}])
    assert latest(a).sha256 == SHA


def test_sha_from_a_checksum_file_beside_the_file():
    sidecar = PUBLIC + ".sha256"
    a = release_json(assets=[{"name": "bureau.bin", "browser_download_url": PUBLIC},
                             {"name": "bureau.bin.sha256", "browser_download_url": sidecar}])
    assert latest(a, {sidecar: f"{SHA}  bureau.bin\n".encode()}).sha256 == SHA
    assert latest(a, {sidecar: SHA.encode()}).sha256 == SHA            # its own file may be the bare hex


def test_a_checksum_file_for_another_file_is_not_used():
    other = "https://github.com/o/r/releases/download/v1.2.3/other.sha256"
    a = release_json(assets=[{"name": "bureau.bin", "browser_download_url": PUBLIC},
                             {"name": "other.sha256", "browser_download_url": other}])
    f = Fake(a, {other: SHA.encode()})
    assert releases.latest(REPO, "", want_bin, f).sha256 is None
    assert len(f.calls) == 1


def test_an_unavailable_published_checksum_file_is_fatal():
    sidecar = PUBLIC + ".sha256"
    a = release_json(assets=[{"name": "bureau.bin", "browser_download_url": PUBLIC},
                             {"name": "bureau.bin.sha256", "browser_download_url": sidecar}])

    def get(url, headers=None, **kw):
        if url == API_LIST:
            return json.dumps([a]).encode()
        raise OSError("down")
    with pytest.raises(releases.ReleaseError, match="checksum file"):
        releases.latest(REPO, "", want_bin, get)


def test_sha_from_the_notes():
    assert latest(release_json(body=f"Notes\n\nSHA-256: {SHA}\n")).sha256 == SHA      # one file: unnamed is ok
    assert latest(release_json(body=f"{SHA}  bureau.bin\n")).sha256 == SHA
    assert latest(release_json(body="no hash here")).sha256 is None


def test_sha_in_the_notes_of_a_two_file_release_must_name_the_file():
    two = [{"name": "bureau.bin", "browser_download_url": PUBLIC},
           {"name": "Bureau-Setup-1.exe", "browser_download_url": "https://github.com/o/r/a.exe"}]
    other = "f" * 64
    unnamed = latest(release_json(assets=two, body=f"SHA-256: {other}\n"))
    assert unnamed.sha256 is None                                          # could be the other file's
    named = latest(release_json(assets=two, body=f"{other}  Bureau-Setup-1.exe\n{SHA} *bureau.bin\n"))
    assert named.sha256 == SHA


def test_sha_from_ignores_longer_hex_and_other_names():
    assert releases.sha_from("a" * 65 + "  bureau.bin", "bureau.bin") is None
    assert releases.sha_from(f"{SHA}  bureau.bin.old", "bureau.bin") is None
    assert releases.sha_from(f"{SHA}  my-bureau.bin", "bureau.bin") is None


# ---- download ------------------------------------------------------------------------------------

def rel(**kw):
    base = dict(tag="v1.2.3", version="1.2.3", name="bureau.bin", url=PUBLIC, size=len(PAYLOAD), api_url=API_ASSET)
    return releases.Release(**{**base, **kw})


def test_download_checks_size_and_hash():
    f = Fake(0, {PUBLIC: PAYLOAD})
    assert releases.download(rel(sha256=SHA), "", 10000, f) == PAYLOAD
    assert f.calls[0][2]["max_bytes"] == len(PAYLOAD) + releases.SLACK_BYTES       # the published size caps it
    with pytest.raises(ReleaseError, match="SHA-256"):
        releases.download(rel(sha256="0" * 64), "", 1000, f)
    with pytest.raises(ReleaseError, match="GitHub says"):
        releases.download(rel(size=len(PAYLOAD) + 1), "", 1000, f)
    assert releases.download(rel(size=0), "", 1000, f) == PAYLOAD                   # no size, no hash: fine
    assert f.calls[-1][2]["max_bytes"] == 1000


def test_download_with_token_goes_through_the_api():
    f = Fake(0, {API_ASSET: PAYLOAD})
    assert releases.download(rel(), "tok", 1000, f) == PAYLOAD
    url, headers, _ = f.calls[0]
    assert url == API_ASSET
    assert headers == {"Accept": "application/octet-stream", "Authorization": "Bearer tok"}


def test_download_without_token_uses_the_public_link():
    f = Fake(0, {PUBLIC: PAYLOAD})
    releases.download(rel(), "", 1000, f)
    assert f.calls[0][:2] == (PUBLIC, {})


def test_checksum_file_is_read_through_the_api_with_token():
    sidecar = PUBLIC + ".sha256"
    a = release_json(assets=[
        {"name": "bureau.bin", "browser_download_url": PUBLIC, "url": API_ASSET},
        {"name": "bureau.bin.sha256", "browser_download_url": sidecar, "url": API_SHA}])
    f = Fake(a, {API_SHA: f"{SHA}  bureau.bin".encode()})
    assert releases.latest(REPO, "tok", want_bin, f).sha256 == SHA
    assert f.calls[1][:2] == (API_SHA, {"Accept": "application/octet-stream", "Authorization": "Bearer tok"})


# ---- the real fetch, with a fake opener: hosts, token, redirects ----------------------------------

class FakeOpener:
    def __init__(self, body=b"{}"):
        self.body, self.requests = body, []

    def open(self, req, timeout=0):
        self.requests.append(req)
        import io
        return io.BytesIO(self.body)


@pytest.fixture
def opener(monkeypatch):
    o = FakeOpener()
    monkeypatch.setattr(releases, "_opener", o)
    return o


@pytest.mark.parametrize("url", [
    "http://github.com/x", "https://github.com.evil.example/x", "https://evil.example/x",
    "https://objects.githubusercontent.com/x",          # a file host is only ever reached by a redirect
    "ftp://github.com/x", "file:///etc/passwd"])
def test_http_get_refuses_other_hosts(opener, url):
    with pytest.raises(ReleaseError, match="not GitHub"):
        releases.http_get(url)
    assert opener.requests == []


def test_http_get_sends_the_token_to_the_api_only(opener):
    h = {"Authorization": "Bearer tok"}
    releases.http_get("https://api.github.com/repos/o/r/releases/latest", h)
    releases.http_get("https://github.com/o/r/releases/download/v1/x.exe", h)
    assert opener.requests[0].get_header("Authorization") == "Bearer tok"
    assert opener.requests[1].get_header("Authorization") is None
    assert opener.requests[0].get_header("User-agent") == releases.USER_AGENT


def test_http_get_caps_the_reply(monkeypatch):
    monkeypatch.setattr(releases, "_opener", FakeOpener(b"x" * 100))
    with pytest.raises(ReleaseError, match="KB"):
        releases.http_get("https://api.github.com/x", max_bytes=10)
    assert releases.http_get("https://api.github.com/x", max_bytes=100) == b"x" * 100


def test_guard_drops_the_token_on_a_cross_host_redirect():
    req = urllib.request.Request(API_ASSET, headers={"Authorization": "Bearer tok"})
    new = releases._Guard().redirect_request(req, None, 302, "Found", {},
                                             "https://objects.githubusercontent.com/github-production-release-asset/7")
    assert new is not None
    assert "Authorization" not in new.headers and "Authorization" not in new.unredirected_hdrs


def test_guard_refuses_redirects_off_github():
    req = urllib.request.Request(API_ASSET)
    for bad in ("https://evil.example/x", "http://objects.githubusercontent.com/x",
                "https://githubusercontent.com.evil.example/x"):
        with pytest.raises(urllib.error.URLError):
            releases._Guard().redirect_request(req, None, 302, "Found", {}, bad)


def test_a_published_checksum_file_that_cannot_be_read_fails_closed():
    sidecar = PUBLIC + ".sha256"
    a = release_json(assets=[{"name": "bureau.bin", "browser_download_url": PUBLIC},
                             {"name": "bureau.bin.sha256", "browser_download_url": sidecar}])

    def get(url, headers=None, **kw):
        if url == API_LIST:
            return json.dumps([a]).encode()
        raise OSError("down")
    with pytest.raises(ReleaseError, match="checksum"):
        releases.latest(REPO, "", want_bin, get)


def test_http_get_turns_a_cut_short_reply_into_ReleaseError(monkeypatch):
    import http.client

    class Cut:
        def open(self, req, timeout=0):
            raise http.client.IncompleteRead(b"x", 10)
    monkeypatch.setattr(releases, "_opener", Cut())
    with pytest.raises(ReleaseError, match="incomplete"):
        releases.http_get("https://api.github.com/x")
