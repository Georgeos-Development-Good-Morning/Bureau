"""Asking the board before a firmware update, and offering releases from GitHub.

The board is a small HTTP server that follows the /update/request -> /update/status -> /update
conversation (see ota.py); GitHub is a function the tests hand in. The point of most tests: the
image is not downloaded, and nothing is sent to /update, until the board has said Allow.
"""

from __future__ import annotations

import hashlib
import http.server
import json
import struct
import threading
import urllib.error

import pytest

from bureau.board import BoardLink
from bureau import ota, updates
from bureau.updates import NoRelease, Release, State, UpdateError, Updater

TOKEN = "secret"
BOARD_RUNS = "0.2.1000"


def make_image(version: str, size: int = 6000) -> bytes:
    head = bytes([0xE9]) + b"\0" * (ota.DESC_OFFSET - 1)
    desc = struct.pack("<IIII", 0xABCD5432, 0, 0, 0) + version.encode().ljust(32, b"\0") + b"bureau".ljust(32, b"\0")
    return (head + desc).ljust(size, b"x")


class FakeBoard:
    """answer: what /update/status says once asked: allowed | denied | timeout | asking (forever).
    request: what /update/request says: ok | allowed | busy | cooldown | old (404) | wait_s."""

    def __init__(self, answer="allowed", request="ok"):
        self.answer, self.request = answer, request
        self.requests: list[dict] = []
        self.posted: list[dict] = []
        board = self

        class H(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def _send(self, code, body=b""):
                self.send_response(code)
                self.end_headers()
                self.wfile.write(body if isinstance(body, bytes) else body.encode())

            def do_POST(self):
                n = int(self.headers.get("Content-Length", 0))
                body = self.rfile.read(n)
                if self.headers.get("X-Bureau-Token") != TOKEN:
                    return self._send(401, "bad token")
                if self.path == "/update/request":
                    board.requests.append({k.lower(): v for k, v in self.headers.items()})
                    if board.request == "old":
                        return self._send(404)
                    if board.request == "busy":
                        return self._send(409, "another update is waiting")
                    if board.request == "cooldown":
                        return self._send(429, "refused a moment ago")
                    state = "allowed" if board.request == "allowed" else "asking"
                    return self._send(200, json.dumps({"id": "0123456789abcdef", "state": state, "wait_s": 1}))
                if self.path == "/update":
                    ok = self.headers.get("X-Bureau-Grant") == "0123456789abcdef" or board.request == "old"
                    board.posted.append({"size": len(body), "grant": self.headers.get("X-Bureau-Grant"),
                                         "force": self.headers.get("X-Bureau-Force")})
                    if ok and board.request != "unsigned":
                        return self._send(200, "updated; the board is restarting")
                    return self._send(400, "not signed with this board's key (or damaged)")
                self._send(404)

            def do_GET(self):
                if self.path == "/update/status":
                    return self._send(200, json.dumps({"state": board.answer, "remaining_s": 5}))
                self._send(404)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.port = self.server.server_address[1]

    def close(self):
        self.server.shutdown()


@pytest.fixture
def fast_polls(monkeypatch):
    monkeypatch.setattr(ota, "POLL_S", 0.01)
    monkeypatch.setattr(ota, "CALL_TIMEOUT_S", 1.0)
    monkeypatch.setattr(ota, "ASK_SLACK_S", 0.3)


@pytest.fixture
def board(request):
    boards = []

    def make(**kw):
        b = FakeBoard(**kw)
        boards.append(b)
        return b

    yield make
    for b in boards:
        b.close()


# ---- versions ---------------------------------------------------------------------------------

def test_the_version_inside_an_image():
    assert ota.image_version(make_image("0.2.1234")) == "0.2.1234"
    assert ota.image_version(bytes([0xE9]) + b"x" * 200) is None
    assert ota.image_version(b"") is None


# ---- GitHub's answers ---------------------------------------------------------------------------

URL = "https://github.com/Georgeos-Development-Good-Morning/Bureau/releases/download/v0.2.1001/bureau.bin"


def release_json(tag="v0.2.1001", assets=None, body="", **extra):
    if assets is None:
        assets = [{"name": "bureau.bin", "size": 6000, "browser_download_url": URL}]
    return {"tag_name": tag, "assets": assets, "body": body, **extra}


def getter(api, files=None, calls=None):
    """A `get` that answers the API call with `api` (a list of releases, one release dict standing
    for a list of one, or an HTTP status) and downloads from `files`."""
    files = files or {}

    def get(url, headers=None, max_bytes=0, timeout=0):
        if calls is not None:
            calls.append(url)
        if url.startswith(updates.API):
            if isinstance(api, int):
                raise urllib.error.HTTPError(url, api, "x", {}, None)
            return json.dumps(api if isinstance(api, list) else [api]).encode()
        return files[url]

    return get


def test_no_release_yet_is_not_an_error():
    with pytest.raises(NoRelease, match="no releases yet"):
        updates.fetch_latest(get=getter(404))


def test_a_release_without_the_firmware_attached():
    with pytest.raises(NoRelease, match="no published release has bureau.bin attached"):
        updates.fetch_latest(get=getter(release_json(assets=[{"name": "notes.txt", "browser_download_url": URL}])))
    with pytest.raises(NoRelease):
        updates.fetch_latest(get=getter(release_json(draft=True)))


def test_a_newer_companion_release_does_not_hide_the_firmware():
    companion = release_json("v0.3.0", [{"name": "Bureau-Setup-0.3.0.exe", "browser_download_url": URL + ".exe"}])
    assert updates.fetch_latest(get=getter([companion, release_json()])).tag == "v0.2.1001"
    with pytest.raises(NoRelease, match="bureau.bin"):
        updates.fetch_latest(get=getter([companion]))


def test_download_checks_the_esp_image_magic():
    image = make_image("0.2.1001")
    rel = Release("v0.2.1001", "0.2.1001", "bureau.bin", URL, len(image))
    assert updates.download(rel, getter({}, {URL: image})) == image
    with pytest.raises(UpdateError, match="isn't ESP32"):
        updates.download(Release("v1", "1", "bureau.bin", URL), getter({}, {URL: b"<html>"}))
    with pytest.raises(UpdateError, match="SHA-256"):       # releases.download's checks apply
        updates.download(Release("v0.2.1001", "0.2.1001", "bureau.bin", URL, len(image), "0" * 64), getter({}, {URL: image}))


# ---- the offer: nothing before Allow ------------------------------------------------------------------

def updater(board, tmp_path, api, files=None, calls=None, **kw):
    return Updater(BoardLink("127.0.0.1", board.port, token=TOKEN), state=State(tmp_path / "updates-state.json"),
                   get=getter(api, files, calls), computer="DESK", **kw)


def newer_release(image):
    return release_json(assets=[{"name": "bureau.bin", "size": len(image), "browser_download_url": URL,
                                 "digest": "sha256:" + hashlib.sha256(image).hexdigest()}])


def test_allowed_on_the_board_then_download_then_install(board, tmp_path, fast_polls):
    b = board(answer="allowed")
    image = make_image("0.2.1001")
    calls: list[str] = []
    up = updater(b, tmp_path, newer_release(image), {URL: image}, calls)
    out = up.offer(BOARD_RUNS)
    assert out.kind == "installed"
    assert b.requests[0]["x-bureau-source"] == "github" and b.requests[0]["x-bureau-version"] == "0.2.1001"
    assert b.posted == [{"size": len(image), "grant": "0123456789abcdef", "force": None}]
    assert calls == [f"{updates.API}/repos/{updates.RELEASES_REPO}/releases?per_page=30", URL]


@pytest.mark.parametrize("answer, kind", [("denied", "denied"), ("timeout", "unanswered"), ("asking", "unanswered")])
def test_nothing_is_downloaded_or_sent_unless_allowed(board, tmp_path, fast_polls, answer, kind):
    b = board(answer=answer)
    image = make_image("0.2.1001")
    calls: list[str] = []
    out = updater(b, tmp_path, newer_release(image), {URL: image}, calls).offer(BOARD_RUNS)
    assert out.kind == kind
    assert URL not in calls and b.posted == []


@pytest.mark.parametrize("request_kind", ["busy", "cooldown", "old"])
def test_a_board_that_cannot_ask_gets_nothing(board, tmp_path, fast_polls, request_kind):
    b = board(request=request_kind)
    image = make_image("0.2.1001")
    calls: list[str] = []
    out = updater(b, tmp_path, newer_release(image), {URL: image}, calls).offer(BOARD_RUNS)
    assert out.kind == "failed" and URL not in calls and b.posted == []
    if request_kind == "old":
        assert "by hand" in out.message


def test_an_unreachable_board_is_reported_and_nothing_is_queued(tmp_path, fast_polls):
    b = FakeBoard()
    port = b.port
    b.close()
    image = make_image("0.2.1001")
    calls: list[str] = []
    up = Updater(BoardLink("127.0.0.1", port, token=TOKEN), state=State(tmp_path / "s.json"), get=getter(newer_release(image), {URL: image}, calls))
    out = up.offer(BOARD_RUNS)
    assert out.kind == "failed" and "can't reach the board" in out.message and URL not in calls


def test_same_older_and_unknown_versions_never_touch_the_board(board, tmp_path):
    b = board()
    image = make_image("0.2.1000")
    for tag in ("v0.2.1000", "v0.2.900", "v0.1.99999"):
        rel = release_json(tag=tag)
        out = updater(b, tmp_path, rel, {URL: image}).offer(BOARD_RUNS)
        assert out.kind == "current"
    assert updater(b, tmp_path, release_json()).offer(None).kind == "failed"      # board version unknown
    assert b.requests == []


def test_no_release_and_no_asset_are_quiet(board, tmp_path):
    b = board()
    assert updater(b, tmp_path, 404).offer(BOARD_RUNS).kind == "none"
    assert updater(b, tmp_path, release_json(assets=[])).offer(BOARD_RUNS).kind == "none"
    assert b.requests == []


def test_a_declined_version_is_not_offered_again(board, tmp_path, fast_polls):
    b = board(answer="denied")
    image = make_image("0.2.1001")
    up = updater(b, tmp_path, newer_release(image), {URL: image})
    assert up.offer(BOARD_RUNS).kind == "denied"
    assert up.offer(BOARD_RUNS).kind == "declined"
    assert len(b.requests) == 1
    # It survives a restart (the state is a file) ...
    again = updater(b, tmp_path, newer_release(image), {URL: image})
    assert again.offer(BOARD_RUNS).kind == "declined"
    # ... but a newer release is a new question.
    image2 = make_image("0.2.1002")
    rel2 = release_json(tag="v0.2.1002", assets=[{"name": "bureau.bin", "size": len(image2), "browser_download_url": URL}])
    assert updater(b, tmp_path, rel2, {URL: image2}).find(BOARD_RUNS).kind == "available"


def test_an_unanswered_question_is_not_repeated_straight_away(board, tmp_path, fast_polls):
    b = board(answer="timeout")
    image = make_image("0.2.1001")
    up = updater(b, tmp_path, newer_release(image), {URL: image})
    assert up.offer(BOARD_RUNS).kind == "unanswered"
    assert up.offer(BOARD_RUNS).kind == "offered-later"
    assert len(b.requests) == 1


def test_a_hash_mismatch_is_not_installed(board, tmp_path, fast_polls):
    b = board(answer="allowed")
    image = make_image("0.2.1001")
    rel = release_json(assets=[{"name": "bureau.bin", "size": len(image), "browser_download_url": URL,
                                "digest": "sha256:" + "0" * 64}])
    out = updater(b, tmp_path, rel, {URL: image}).offer(BOARD_RUNS)
    assert out.kind == "failed" and "SHA-256" in out.message and b.posted == []


def test_an_image_that_is_not_newer_than_its_tag_claims_is_not_sent(board, tmp_path, fast_polls):
    b = board(answer="allowed")
    image = make_image("0.2.900")                       # the tag says newer, the image says older
    out = updater(b, tmp_path, newer_release(image), {URL: image}).offer(BOARD_RUNS)
    assert out.kind == "failed" and "not newer" in out.message and b.posted == []


def test_a_signed_update_board_refusing_the_release_image_says_why(board, tmp_path, fast_polls):
    b = board(answer="allowed", request="ok")
    b.request = "ok"
    image = make_image("0.2.1001")
    # The fake refuses the image the way a signed-update board does.
    orig = b.server.RequestHandlerClass.do_POST

    def refusing(self):
        b.request = "unsigned" if self.path == "/update" else b.request
        orig(self)

    b.server.RequestHandlerClass.do_POST = refusing
    up = updater(b, tmp_path, newer_release(image), {URL: image})
    out = up.offer(BOARD_RUNS)
    assert out.kind == "refused" and "signed with its own key" in out.message
    assert up.state.declined("v0.2.1001")           # not retried every few hours


def test_check_update_only_looks(board, tmp_path, capsys, monkeypatch):
    from bureau import config

    b = board()
    image = make_image("0.2.1001")
    fake_get = getter(newer_release(image), {URL: image})
    monkeypatch.setattr(updates, "Updater", lambda *a, **k: Updater(*a, state=State(tmp_path / "s.json"),
                                                                    get=fake_get, **{x: y for x, y in k.items() if x != "state"}))
    cfg = config.Config(host="127.0.0.1", port=b.port, token=TOKEN)
    assert updates.check_update_main(cfg, "0.2.1000") == 0
    out = capsys.readouterr().out
    assert "v0.2.1001 is available" in out and "not installed" in out
    assert b.requests == [] and b.posted == []


# ---- bureau update: the question comes first -----------------------------------------------------------

def run_update(tmp_path, port, force=False):
    f = tmp_path / "bureau.bin"
    f.write_bytes(make_image("0.2.1001"))
    return ota.send_update(BoardLink("127.0.0.1", port, token=TOKEN), str(f), force=force)


def test_bureau_update_waits_for_allow_then_sends_with_the_grant(board, tmp_path, fast_polls, capsys):
    b = board(answer="allowed")
    assert run_update(tmp_path, b.port, force=True)
    assert b.requests[0]["x-bureau-force"] == "1" and b.requests[0]["x-bureau-version"] == "0.2.1001"
    assert b.posted[0]["grant"] == "0123456789abcdef" and b.posted[0]["force"] == "1"
    assert "allowed on the board" in capsys.readouterr().out


@pytest.mark.parametrize("answer, said", [("denied", "refused on the board"), ("timeout", "nobody answered on the board")])
def test_bureau_update_prints_why_it_did_not_start(board, tmp_path, fast_polls, capsys, answer, said):
    b = board(answer=answer)
    assert not run_update(tmp_path, b.port)
    assert said in capsys.readouterr().out
    assert b.posted == []


def test_bureau_update_with_the_board_off_says_so_and_queues_nothing(tmp_path, capsys, fast_polls):
    b = FakeBoard()
    port = b.port
    b.close()
    assert not run_update(tmp_path, port)
    out = capsys.readouterr().out
    assert "can't reach the board" in out and "Nothing was sent or queued" in out


def test_bureau_update_to_an_older_board_sends_directly(board, tmp_path, fast_polls, capsys):
    b = board(request="old")
    assert run_update(tmp_path, b.port)
    assert b.posted and b.posted[0]["grant"] is None
    assert "before updates asked" in capsys.readouterr().out


def test_busy_board_is_reported(board, tmp_path, fast_polls, capsys):
    b = board(request="busy")
    assert not run_update(tmp_path, b.port)
    assert "another update is waiting" in capsys.readouterr().out
    assert b.posted == []


# ---- review fixes: the board's wait, one offer at a time, the token rule ----------------------

class FakeCalls:
    """Stands in for ota._call: the board says `asking` (with `wait_s`) and then keeps asking."""

    def __init__(self, wait_s):
        self.wait_s, self.polls = wait_s, 0

    def __call__(self, link, method, path, *a, **kw):
        if path == "/update/request":
            return 200, json.dumps({"id": "0123456789abcdef", "state": "asking", "wait_s": self.wait_s})
        self.polls += 1
        assert self.polls < 1000, "never stopped waiting"
        return 200, json.dumps({"state": "asking"})


@pytest.mark.parametrize("wait_s", ["Infinity", 1e9, -5, 0, "NaN"])
def test_an_unreasonable_wait_from_the_board_is_taken_as_60_s(monkeypatch, wait_s):
    calls = FakeCalls(float(wait_s) if isinstance(wait_s, str) else wait_s)
    monkeypatch.setattr(ota, "_call", calls)
    now = [0.0]
    asked = ota.ask_board(BoardLink("127.0.0.1", 1, token=TOKEN), sleep=lambda s: now.__setitem__(0, now[0] + s),
                          clock=lambda: now[0])
    assert asked.kind == "timeout"
    assert calls.polls == pytest.approx((60 + ota.ASK_SLACK_S) / ota.POLL_S, abs=2)


def test_the_wait_stops_when_the_session_ends(monkeypatch):
    calls = FakeCalls(60)
    monkeypatch.setattr(ota, "_call", calls)
    stop = threading.Event()
    stop.set()
    asked = ota.ask_board(BoardLink("127.0.0.1", 1, token=TOKEN), sleep=lambda s: None, stop=stop)
    assert asked.kind == "error" and calls.polls == 0


def test_only_one_offer_is_in_flight(tmp_path):
    up = Updater(BoardLink("127.0.0.1", 1, token=TOKEN), state=State(tmp_path / "s.json"),
                 get=lambda *a, **kw: pytest.fail("looked while another offer was in flight"))
    with up._in_flight:
        assert up.offer(BOARD_RUNS).kind == "busy"


def test_the_updaters_read_the_keychain_token_without_a_github_section(monkeypatch):
    from bureau import config
    monkeypatch.setenv("BUREAU_GITHUB_TOKEN", "ghp_from_the_keychain")
    assert config.github_token(config.Config()) == "ghp_from_the_keychain"


def test_tests_never_reach_the_real_keychain(monkeypatch):
    # conftest puts keyring's null backend in place: with no environment token there is none.
    import keyring

    from bureau import config
    monkeypatch.delenv("BUREAU_GITHUB_TOKEN", raising=False)
    assert type(keyring.get_keyring()).__module__ == "keyring.backends.null"
    assert config.github_token(config.Config()) == ""


def test_the_updaters_token_is_redacted(monkeypatch):
    from bureau import app, config, redact
    monkeypatch.setenv("BUREAU_GITHUB_TOKEN", "ghp_from_the_keychain")
    monkeypatch.setattr(config, "load", lambda: config.Config())
    seen = []

    class Stop(Exception):
        pass

    def install(secrets):
        seen.extend(secrets)
        raise Stop
    monkeypatch.setattr(redact, "install", install)
    with pytest.raises(Stop):
        app.build_companion(no_token_hint="")
    assert "ghp_from_the_keychain" in seen
