"""Regression tests for companion credential binding, update trust and local hardening."""

from __future__ import annotations

import asyncio
import hashlib
import http.client
import http.server
import json
import os
import stat
import struct
import sys
import threading
import zlib
from contextlib import asynccontextmanager
from types import SimpleNamespace

import keyring
import pytest

from bureau import app, autostart, config, debug, ota, pairing, protocol, providers, releases, selfupdate, tls, updates
from bureau.board import AuthError, BoardLink, CredentialError
from bureau.paths import atomic_write_bytes, atomic_write_text
from bureau.providers.base import Shortcut
from bureau.providers.common.lights import LightConfig
from bureau.single_instance import InstanceLock
from bureau.tools import mock_board

TOKEN = "a" * 64
NEW_TOKEN = "b" * 64
GRANT = "0123456789abcdef"


@pytest.fixture
def keychain(monkeypatch):
    entry = {}
    monkeypatch.delenv("BUREAU_TOKEN", raising=False)
    monkeypatch.setattr(keyring, "get_password", lambda service, user: entry.get(user))
    monkeypatch.setattr(keyring, "set_password", lambda service, user, raw: entry.update({user: raw}))
    return entry


@pytest.fixture(scope="module")
def certificates(tmp_path_factory):
    pytest.importorskip("cryptography")
    folder = tmp_path_factory.mktemp("identities")
    return tuple(mock_board.make_identity(folder, name)[0].read_text() for name in ("first", "second"))


def config_link() -> BoardLink:
    return BoardLink.from_config(config.load())


@pytest.mark.parametrize("defect", ["missing", "malformed", "oversized", "other-board", "moved", "unreadable"])
def test_bound_token_cannot_be_used_without_its_original_pin(keychain, certificates, defect, tmp_path, monkeypatch):
    first, second = certificates
    path = tls.save_cert(first)
    config.set_board_credential(TOKEN, first)
    assert json.loads(keychain["board-token"]) == {
        "v": 1, "token": TOKEN, "transport": "tls", "cert_sha256": tls.cert_sha256(first),
    }
    assert config.get_token() == TOKEN and config_link().connect_args()["server_hostname"] == tls.SERVER_NAME
    if defect == "missing":
        path.unlink()
    elif defect == "malformed":
        path.write_text("not a cert")
    elif defect == "oversized":
        path.write_bytes(b"x" * (tls.MAX_CERT_BYTES + 1))
    elif defect == "other-board":
        tls.save_cert(second)
    elif defect == "moved":
        monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path))
    else:
        path.unlink()
        path.mkdir()
    link = config_link()
    with pytest.raises(CredentialError):
        link.connect_args()
    with pytest.raises(CredentialError):
        link.request("GET", "/status", opener=SimpleNamespace(open=lambda *a, **k: pytest.fail("sent a request")))


def test_environment_token_keeps_tls_and_cannot_bypass_a_binding(keychain, certificates, monkeypatch, caplog):
    first, second = certificates
    tls.save_cert(first)
    config.set_board_credential(TOKEN, first)
    monkeypatch.setenv("BUREAU_TOKEN", NEW_TOKEN)
    assert config_link().token == NEW_TOKEN
    assert config_link().url.startswith("wss://") and "requires TLS" in caplog.text
    assert NEW_TOKEN not in caplog.text
    tls.save_cert(second)
    with pytest.raises(CredentialError):
        config_link().connect_args()
    tls.forget_cert()
    with pytest.raises(CredentialError):
        config_link().connect_args()


def test_legacy_token_and_explicit_plaintext_credential(keychain):
    keychain["board-token"] = TOKEN
    assert config.get_board_credential() == config.BoardCredential(TOKEN, "legacy")
    assert config_link().connect_args() == {"proxy": None, "host": "bureau.local", "port": 80}
    config.set_board_credential(NEW_TOKEN)
    assert config.get_board_credential() == config.BoardCredential(NEW_TOKEN, "plaintext")
    assert config.get_token() == NEW_TOKEN


def test_set_token_validates_tls_binding_on_rotation(keychain, certificates):
    first, second = certificates
    # Fresh manual setup on a legacy board without a certificate still works.
    config.set_token(TOKEN)
    assert keychain["board-token"] == TOKEN

    # With a bound TLS credential, rotating while the matching pin is intact preserves TLS binding.
    path = tls.save_cert(first)
    config.set_board_credential(TOKEN, first)
    config.set_token(NEW_TOKEN)
    assert json.loads(keychain["board-token"]) == {
        "v": 1, "token": NEW_TOKEN, "transport": "tls", "cert_sha256": tls.cert_sha256(first),
    }

    # Missing TLS pin: set_token must fail closed instead of downgrading to a raw legacy token.
    path.unlink()
    with pytest.raises(CredentialError):
        config.set_token(TOKEN)
    assert json.loads(keychain["board-token"])["transport"] == "tls"

    # Different valid TLS pin: set_token must refuse to bind to an unconfirmed certificate.
    tls.save_cert(second)
    with pytest.raises(CredentialError):
        config.set_token(TOKEN)
    assert json.loads(keychain["board-token"])["cert_sha256"] == tls.cert_sha256(first)


def test_legacy_tls_credential_migrates_durably_to_bound_tls(keychain, certificates):
    first, _ = certificates
    path = tls.save_cert(first)
    keychain["board-token"] = TOKEN  # pre-binding raw token + saved pin

    link = config_link()
    assert link.connect_args()["server_hostname"] == tls.SERVER_NAME
    assert json.loads(keychain["board-token"]) == {
        "v": 1, "token": TOKEN, "transport": "tls", "cert_sha256": tls.cert_sha256(first),
    }

    # A fresh BoardLink in a new process must fail closed if the pin disappears after migration.
    path.unlink()
    fresh = config_link()
    with pytest.raises(CredentialError):
        fresh.connect_args()


def test_malformed_credential_fails_closed(keychain):
    keychain["board-token"] = '{"v":true,"token":"' + TOKEN + '","transport":"tls","cert_sha256":""}'
    with pytest.raises(CredentialError, match="malformed"):
        config_link().connect_args()


def test_repair_rolls_back_the_pin_and_blocks_traffic_during_keychain_failure(keychain, certificates, monkeypatch):
    first, second = certificates
    tls.save_cert(first)
    keychain["board-token"] = TOKEN  # a legacy TLS pairing
    write = keyring.set_password

    def fail_new_generation(service, user, data):
        if json.loads(data)["token"] == NEW_TOKEN:
            assert tls.load_cert() == second
            with pytest.raises(CredentialError):
                config_link().connect_args()
            raise OSError("keychain failure")
        write(service, user, data)

    monkeypatch.setattr(keyring, "set_password", fail_new_generation)

    async def request(*args):
        return NEW_TOKEN

    monkeypatch.setattr(pairing, "request_token", request)
    answers = iter(("yes", "123456"))
    assert pairing.run("board.local", None, "board.local", 80, None, ask=lambda _: next(answers),
                       peek=lambda *_: second, out=lambda _: None) == 1
    assert tls.load_cert() == first
    assert config_link().token == TOKEN
    assert config_link().connect_args()["server_hostname"] == tls.SERVER_NAME


def test_pair_can_recover_from_malformed_pin_and_credentials(keychain, certificates, monkeypatch):
    _, second = certificates
    path = tls.cert_path()
    path.write_text("malformed")
    keychain["board-token"] = "{}"

    async def request(*args):
        return NEW_TOKEN

    monkeypatch.setattr(pairing, "request_token", request)
    answers = iter(("yes", "123456"))
    assert pairing.run("board.local", None, "board.local", 80, None, ask=lambda _: next(answers),
                       peek=lambda *_: second, out=lambda _: None) == 0
    assert tls.load_cert() == second
    assert config_link().connect_args()["server_hostname"] == tls.SERVER_NAME
    assert config_link().token == NEW_TOKEN
    assert list(path.parent.glob("*.backup")) == []


def test_first_pair_with_no_tls_advertisement_probes_before_asking_for_any_code():
    probed = []

    def peek(host, port):
        probed.append((host, port))
        raise ConnectionRefusedError

    assert pairing.run(None, None, "bureau.local", 80, None, ask=lambda _: pytest.fail("asked for code"),
                       find=lambda: [pairing.Board("Board", "board.local", 80, "192.0.2.1")],
                       peek=peek, save=lambda _: pytest.fail("saved credentials"), out=lambda _: None) == 1
    assert probed == [("192.0.2.1", 443)]


@pytest.mark.parametrize("token,error,state", [("", AuthError, "unpaired"), ("ab\ncd", CredentialError, "credentials")])
async def test_bad_credentials_never_open_a_websocket(token, error, state, monkeypatch):
    monkeypatch.setattr(app.websockets, "connect", lambda *a, **k: pytest.fail("dialled"))
    companion = app.Companion(config.Config(token=token), providers.load())
    with pytest.raises(error):
        await companion.run(once=True)
    assert companion.state == state


async def test_refresh_runs_off_the_event_loop_and_recovers_after_pairing(monkeypatch):
    calls = []
    event_thread = threading.get_ident()
    tokens = iter(("", TOKEN))
    link = BoardLink()

    def refresh():
        calls.append(threading.get_ident())
        return next(tokens), ""

    link._source = refresh

    @asynccontextmanager
    async def connect(*args, **kwargs):
        assert kwargs["max_size"] == 65536 and link.token == TOKEN
        yield None

    async def sleep(seconds):
        assert seconds == 5 and companion.state == "unpaired"

    async def session(ws):
        raise asyncio.CancelledError

    monkeypatch.setattr(app.websockets, "connect", connect)
    monkeypatch.setattr(app.asyncio, "sleep", sleep)
    companion = app.Companion(config.Config(), providers.load(), link)
    monkeypatch.setattr(companion, "session", session)
    with pytest.raises(asyncio.CancelledError):
        await companion.run()
    assert len(calls) == 2 and all(tid != event_thread for tid in calls)


async def test_normal_websocket_close_ends_the_firmware_worker(monkeypatch):
    started = asyncio.Event()
    stopped = asyncio.Event()

    class WebSocket:
        async def send(self, _):
            pass

        async def recv(self):
            return protocol.Message("welcome", {"firmware": "1.2.0"}).encode()

        def __aiter__(self):
            return self

        async def __anext__(self):
            await started.wait()
            raise StopAsyncIteration

    async def firmware_updates():
        started.set()
        try:
            await asyncio.Future()
        finally:
            stopped.set()

    c = app.Companion(config.Config(token=TOKEN), providers.load())
    monkeypatch.setattr(c, "active_feeds", lambda: [])
    monkeypatch.setattr(c, "_firmware_updates", firmware_updates)
    await asyncio.wait_for(c.session(WebSocket()), 3)
    assert stopped.is_set()


def test_board_redirect_is_returned_without_a_second_request():
    seen = []

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            seen.append((self.path, self.headers.get("X-Bureau-Token")))
            self.send_response(302)
            self.send_header("Location", "/redirect")
            self.end_headers()

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            link = BoardLink("127.0.0.1", server.server_port, token=TOKEN)
            assert link.request("GET", "/status") == (302, b"")
        finally:
            server.shutdown()
            worker.join()
    assert seen == [("/status", TOKEN)]


async def test_websocket_cross_origin_redirect_is_rejected_for_signin_and_pairing(monkeypatch, caplog):
    target_hits: list[str] = []
    redirect_hits: list[str] = []

    class TargetHandler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *args):
            pass

        def do_GET(self):
            target_hits.append(self.path)
            self.send_response(403)
            self.send_header("Content-Length", "0")
            self.end_headers()

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), TargetHandler) as target:
        target_port = target.server_port

        class RedirectHandler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args):
                pass

            def do_GET(self):
                redirect_hits.append(self.path)
                self.send_response(302)
                self.send_header("Location", f"ws://127.0.0.1:{target_port}/ws")
                self.send_header("Content-Length", "0")
                self.end_headers()

        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), RedirectHandler) as redirector:
            t1 = threading.Thread(target=target.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True)
            t2 = threading.Thread(target=redirector.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True)
            t1.start()
            t2.start()
            try:
                link = BoardLink("127.0.0.1", redirector.server_port, token=TOKEN)
                companion = app.Companion(config.Config(host="127.0.0.1", port=redirector.server_port, token=TOKEN),
                                          providers.load(), link)
                monkeypatch.setattr(companion, "session", lambda ws: pytest.fail("entered session after redirect"))
                await companion.run(once=True)
                assert "cross-origin redirect" in caplog.text
                with pytest.raises(ValueError, match="cross-origin redirect"):
                    await pairing.request_token(link, "123456", "desk", "1.0", "linux", timeout=3.0)
            finally:
                redirector.shutdown()
                target.shutdown()
                t2.join()
                t1.join()
    assert redirect_hits == ["/ws", "/ws"]
    assert target_hits == []


@pytest.mark.parametrize("char", ("\r", "\n", "\x00"))
def test_invalid_token_header_is_rejected_with_a_safe_error(char):
    link = BoardLink(token=f"{TOKEN}{char}{NEW_TOKEN}")
    with pytest.raises(CredentialError) as error:
        link.request("GET", "/debug/perf", opener=SimpleNamespace(open=lambda *a, **k: pytest.fail("sent")))
    assert TOKEN not in str(error.value) and NEW_TOKEN not in str(error.value)


def test_http_incomplete_read_is_a_release_error(monkeypatch):
    class Response:
        def __enter__(self):
            return self

        def __exit__(self, *args):
            pass

        def read(self, _):
            raise http.client.IncompleteRead(b"partial")

    monkeypatch.setattr(releases, "_opener", SimpleNamespace(open=lambda *a, **k: Response()))
    with pytest.raises(releases.ReleaseError, match="incomplete"):
        releases.http_get("https://github.com/download")


def test_releases_http_get_enforces_monotonic_total_deadline(monkeypatch):
    import time

    class SlowResponse:
        def __enter__(self):
            return self

        def __exit__(self, *args):
            pass

        def read1(self, _):
            time.sleep(0.03)
            return b"x"

        read = read1

    monkeypatch.setattr(releases, "_opener", SimpleNamespace(open=lambda *a, **k: SlowResponse()))
    start = time.monotonic()
    with pytest.raises(releases.ReleaseError, match="timed out"):
        releases.http_get("https://github.com/download", timeout=0.12)
    assert time.monotonic() - start < 1.0


@pytest.mark.parametrize("checksum", [b"invalid", f"unparseable {TOKEN} sentence about bureau.bin".encode(),
                                      (f"{TOKEN}  bureau.bin\n{NEW_TOKEN}  bureau.bin").encode()])
def test_bad_or_conflicting_sidecar_blocks_release(checksum):
    url = "https://github.com/org/repo/bureau.bin"
    body = json.dumps([{"tag_name": "v1.2.3", "assets": [
        {"name": "bureau.bin", "browser_download_url": url},
        {"name": "bureau.bin.sha256", "browser_download_url": url + ".sha256"},
    ]}]).encode()
    with pytest.raises(releases.ReleaseError, match="checksum"):
        releases.latest("org/repo", "", lambda name: name == "bureau.bin",
                        lambda address, **kw: checksum if address.endswith(".sha256") else body)


@pytest.mark.parametrize("digest,custom_verifier", [(False, False), (True, True), (True, False)])
def test_unverified_installer_never_runs_or_leaves_staging(digest, custom_verifier, monkeypatch, tmp_path):
    monkeypatch.setattr(selfupdate, "can_self_update", lambda: True)
    monkeypatch.delenv("BUREAU_ALLOW_UNSIGNED_UPDATE", raising=False)
    exe = b"this executable is unsigned"
    rel = releases.Release("v9.0.0", "9.0.0", "Bureau-Setup-9.0.0.exe", "https://github.com/installer",
                           sha256=hashlib.sha256(exe).hexdigest() if digest else None)
    seen = []

    def verifier(path):
        assert path.read_bytes() == exe
        seen.append(path)
        raise ValueError("not trusted")

    with pytest.raises(selfupdate.UpdateError, match="signature" if digest else "checksum"):
        selfupdate.install(rel, lambda _: exe, lambda *a, **k: pytest.fail("launched"),
                           tmp_path, verify=verifier if custom_verifier else None)
    assert len(seen) == int(custom_verifier)
    assert list(tmp_path.iterdir()) == []


def test_explicit_unsigned_installer_escape_hatch_still_requires_sha256(monkeypatch, tmp_path):
    monkeypatch.setattr(selfupdate, "can_self_update", lambda: True)
    monkeypatch.setenv("BUREAU_ALLOW_UNSIGNED_UPDATE", "1")
    exe = b"unsigned test installer"
    digest = hashlib.sha256(exe).hexdigest()
    rel = releases.Release("v9.0.0", "9.0.0", "Bureau-Setup-9.0.0.exe", "https://github.com/installer",
                           sha256=digest)
    launches = []
    out = selfupdate.install(rel, lambda _: exe, lambda args, **kw: launches.append(args),
                             tmp_path, verify=lambda _: pytest.fail("called the verifier despite explicit opt-out"))
    assert launches[0][0] == str(out)
    with pytest.raises(selfupdate.UpdateError, match="SHA-256"):
        selfupdate.install(rel, lambda _: b"tampered", lambda *a, **k: pytest.fail("launched"), tmp_path)


def test_empty_publisher_never_passes_installer_verification(monkeypatch, tmp_path):
    monkeypatch.setattr(selfupdate, "can_self_update", lambda: True)
    monkeypatch.setattr(selfupdate, "EXPECTED_PUBLISHER", "")
    monkeypatch.delenv("BUREAU_UPDATE_PUBLISHER", raising=False)
    monkeypatch.delenv("BUREAU_ALLOW_UNSIGNED_UPDATE", raising=False)
    dummy = tmp_path / "Bureau-Setup-9.0.0.exe"
    dummy.write_bytes(b"exe")
    assert selfupdate._trusted_windows_installer(dummy, "") is False
    with pytest.raises(selfupdate.UpdateError, match="pinned publisher"):
        selfupdate.verify_installer(dummy)
    rel = releases.Release("v9.0.0", "9.0.0", "Bureau-Setup-9.0.0.exe", "https://github.com/installer",
                           sha256=hashlib.sha256(b"exe").hexdigest())
    with pytest.raises(selfupdate.UpdateError, match="pinned publisher"):
        selfupdate.install(rel, lambda _: pytest.fail("downloaded without pinned publisher"),
                           lambda *a, **k: pytest.fail("launched"), tmp_path)


@pytest.mark.parametrize("wait,expected", [(0, 1), (1000, 120), (float("nan"), 60), (float("inf"), 60), ("bad", 60)])
def test_wait_time_is_finite_and_clamped(wait, expected):
    assert ota._wait_seconds(wait) == expected


def test_ota_grant_digest_cancellation_and_header_validation(monkeypatch):
    seen = []
    link = BoardLink(token=TOKEN)

    def request(method, path, *, headers, **kwargs):
        seen.append((method, path, headers))
        return 200, json.dumps({"state": "asking", "id": GRANT}).encode()

    monkeypatch.setattr(link, "request", request)
    cancel = threading.Event()
    asked = ota.ask_board(link, sha256=NEW_TOKEN, cancel=cancel, on_wait=cancel.set)
    assert asked.kind == "cancelled"
    assert seen == [("POST", "/update/request", {"X-Bureau-Sha256": NEW_TOKEN})]
    assert ota.post_image(link, b"image", grant=GRANT, cancel=cancel).kind == "cancelled"
    assert ota.ask_board(link, computer="line\nbreak").kind == "error"
    assert ota.ask_board(link, sha256="bad").kind == "error"
    assert ota.post_image(link, b"image", grant="bad").kind == "failed"
    assert len(seen) == 1
    monkeypatch.setattr(link, "request", lambda *a, **k: (200, b'{"state":"allowed","id":"bad"}'))
    assert ota.ask_board(link).kind == "error"


def _firmware(version: str, size: int = 256) -> bytes:
    raw = bytearray(size)
    raw[0] = ota.ESP_IMAGE_MAGIC
    struct.pack_into("<I", raw, ota.DESC_OFFSET, 0xABCD5432)
    value = version.encode()
    raw[ota.DESC_OFFSET + 16:ota.DESC_OFFSET + 16 + len(value)] = value
    return bytes(raw)


@pytest.mark.parametrize("version,status,kind", [("1.4.0", 200, "failed"), ("v1.3.0", 200, "failed"),
                                                 ("1.3.0", 503, "failed"), ("1.3.0", 400, "refused"),
                                                 ("1.3.0", 200, "installed")])
def test_ota_requires_the_exact_approved_version_and_does_not_decline_on_upload_failure(
        version, status, kind, tmp_path, monkeypatch):
    img = _firmware(version)
    rel = releases.Release("v1.3.0", "1.3.0", "bureau.bin", "https://github.com/image",
                           sha256=hashlib.sha256(img).hexdigest())
    worker = updates.Updater(BoardLink(token=TOKEN), state=updates.State(tmp_path / "state.json"))
    monkeypatch.setattr(worker, "find", lambda _: updates.Outcome("available", release=rel))
    monkeypatch.setattr(updates, "download", lambda *args: img)
    seen = []

    def request(link, method, path, *, headers, **kw):
        seen.append(path)
        if path == "/update/request":
            assert headers["X-Bureau-Sha256"] == rel.sha256
            return 200, json.dumps({"state": "allowed", "id": GRANT}).encode()
        assert headers["X-Bureau-Grant"] == GRANT
        assert version == rel.version
        return status, b"test upload response"

    monkeypatch.setattr(BoardLink, "request", request)
    assert worker.offer("1.2.0").kind == kind
    assert seen == (["/update/request", "/update"] if version == rel.version else ["/update/request"])
    assert not worker.state.declined(rel.tag)


def test_github_firmware_offer_requires_sha256_before_asking_board(tmp_path, monkeypatch):
    rel = releases.Release("v1.3.0", "1.3.0", "bureau.bin", "https://github.com/image", sha256=None)
    worker = updates.Updater(BoardLink(token=TOKEN), state=updates.State(tmp_path / "state.json"))
    monkeypatch.setattr(worker, "find", lambda _: updates.Outcome("available", release=rel))
    monkeypatch.setattr(ota, "ask_board", lambda *a, **k: pytest.fail("asked board without SHA-256"))
    out = worker.offer("1.2.0")
    assert out.kind == "failed" and "SHA-256" in out.message


def test_esp_secure_boot_signature_matches_only_the_pinned_key(tmp_path, monkeypatch, keychain):
    pytest.importorskip("cryptography")
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import padding, rsa

    private = rsa.generate_private_key(public_exponent=65537, key_size=3072)
    other = rsa.generate_private_key(public_exponent=65537, key_size=3072)
    pem = private.public_key().public_bytes(serialization.Encoding.PEM,
                                            serialization.PublicFormat.SubjectPublicKeyInfo).decode()
    wrong_pem = other.public_key().public_bytes(serialization.Encoding.PEM,
                                                serialization.PublicFormat.PKCS1).decode()
    config_path = tmp_path / "config.toml"
    config_path.write_text('[updates]\nsigning_pubkey = "board.pub.pem"\n')
    (tmp_path / "board.pub.pem").write_text(wrong_pem)
    pinned = config.load(config_path).updates.signing_pubkey
    assert pinned == wrong_pem
    image = _firmware("1.3.0", ota.SIG_SECTOR)
    signature = private.sign(image, padding.PSS(mgf=padding.MGF1(hashes.SHA256()), salt_length=32),
                             hashes.SHA256())
    numbers = private.public_key().public_numbers()
    n = numbers.n
    key = struct.pack("<384sI384sI", n.to_bytes(384, "little"), numbers.e,
                      pow(2, 6144, n).to_bytes(384, "little"), -pow(n, -1, 2**32) % 2**32)
    block = b"\xe7\x02\x00\x00" + hashlib.sha256(image).digest() + key + signature[::-1]
    signed = image + (block + struct.pack("<I", zlib.crc32(block)) + bytes(16)).ljust(ota.SIG_SECTOR, b"\xff")
    assert ota.verify_rsa_signature(signed, pem)
    assert not ota.verify_rsa_signature(image, pem)
    assert not ota.verify_rsa_signature(signed, wrong_pem)
    assert not ota.verify_rsa_signature(signed[:240] + b"\1" + signed[241:], pem)

    worker = updates.Updater(BoardLink(token=TOKEN), signing_pubkey_pem=pinned,
                             state=updates.State(tmp_path / "state.json"))
    rel = releases.Release("v1.3.0", "1.3.0", "bureau.bin", "https://github.com/image",
                           sha256=hashlib.sha256(signed).hexdigest())
    monkeypatch.setattr(worker, "find", lambda _: updates.Outcome("available", release=rel))
    monkeypatch.setattr(ota, "ask_board", lambda *a, **k: ota.Asked("allowed", GRANT))
    monkeypatch.setattr(updates, "download", lambda *a: signed)
    monkeypatch.setattr(ota, "post_image", lambda *a, **k: pytest.fail("uploaded wrong-key firmware"))
    assert "configured firmware key" in worker.offer("1.2.0").message


async def test_session_teardown_cancels_one_worker_and_keeps_its_link_snapshot(tmp_path, monkeypatch):
    start, observed, release = (threading.Event() for _ in range(3))
    source = {"token": TOKEN}
    link = BoardLink(source=lambda: (source["token"], ""))
    updater = updates.Updater(link, state=updates.State(tmp_path / "state.json"))
    rel = releases.Release("v1.3.0", "1.3.0", "bureau.bin", "https://github.com/image", sha256=TOKEN)
    monkeypatch.setattr(updater, "find", lambda _: updates.Outcome("available", release=rel))

    def ask(snapshot, *, cancel, **kw):
        start.set()
        assert cancel.wait(3)
        assert snapshot.token == TOKEN
        observed.set()
        assert release.wait(3)
        return ota.Asked("allowed", GRANT)

    async def immediate(_):
        pass

    monkeypatch.setattr(ota, "ask_board", ask)
    monkeypatch.setattr(updates, "download", lambda *a: pytest.fail("downloaded after session teardown"))
    task = asyncio.create_task(updater.run(lambda: "1.2.0", sleep=immediate))
    try:
        assert await asyncio.to_thread(start.wait, 3)
        source["token"] = NEW_TOKEN
        link.refresh()
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        assert await asyncio.to_thread(observed.wait, 3)
        assert updater.offer("1.2.0").kind == "in-flight"
    finally:
        release.set()


@pytest.mark.parametrize("raw", [b"\xff\xff", '{"v":true,"type":"action"}', '{"v":2,"type":"action"}',
                                  "[" * 5000, '{"type":"a","data":' + "9" * 5000 + "}"])
def test_json_decoding_rejects_unsupported_or_unparseable_messages(raw):
    with pytest.raises(protocol.ProtocolError):
        protocol.decode(raw)


async def test_apple_lights_share_the_shortcut_launch_budget(monkeypatch):
    shortcuts = [Shortcut(f"s{i}", "shortcut", "command", "mock") for i in range(app.SHORTCUT_BURST)]
    lights = [LightConfig(id="home", name="Home", kind="apple", shortcut="Home")]
    c = app.Companion(config.Config(shortcuts=shortcuts, lights=lights), providers.load())
    monkeypatch.setattr(c.p.shortcuts, "run", lambda _: None)
    monkeypatch.setattr(c.lights, "handle", lambda _: pytest.fail("launched after reaching shared limit"))
    for s in shortcuts:
        await c._act("shortcut", s.id)
    with pytest.raises(app.ActionError, match="too soon"):
        await c._act("light", "home:run")


def test_diag_writes_are_coalesced_without_losing_the_current_reading(monkeypatch, tmp_path):
    c = app.Companion(config.Config(), providers.load())
    path = tmp_path / "board-diag.json"
    monkeypatch.setattr(c, "diag_path", lambda: path)
    c.on_diag({"firmware": "1.2.0", "rssi": -40})
    c.on_diag({"firmware": "1.2.0", "rssi": -75})
    assert json.loads(path.read_text())["rssi"] == -40
    assert c.last_diag["rssi"] == -75
    c.on_diag({"firmware": "1.2.1", "rssi": -75})
    assert json.loads(path.read_text())["firmware"] == "1.2.1"


def test_site_default_name_keeps_url_credentials_out_of_board_payload(tmp_path, keychain):
    path = tmp_path / "config.toml"
    path.write_text('[[sites]]\nurl = "https://user:password@example.org/private?token=secret"\n')
    assert config.load(path).sites[0].name == "example.org"


def test_invalid_screenshot_is_never_written_or_given_to_pillow(monkeypatch, tmp_path):
    data = bytearray(debug.MAX_BMP)
    data[:2] = b"BM"
    struct.pack_into("<IIIIiiHHII", data, 2, len(data), 0, 66, 40, 800, -480, 1, 16, 3, debug.BMP_PIXELS)
    struct.pack_into("<III", data, 54, 0xF800, 0x07E0, 0x001F)
    assert debug._valid_bmp(data)
    struct.pack_into("<I", data, 54, 0x7C00)
    monkeypatch.setattr(debug, "_get", lambda *a: bytes(data))
    monkeypatch.setattr(debug, "bmp_to_png", lambda _: pytest.fail("given to Pillow"))
    assert not debug.screenshot(BoardLink(token=TOKEN), str(tmp_path / "shot.png"))
    assert list(tmp_path.iterdir()) == []


def test_debug_status_escapes_control_characters_and_redacts_token(capsys, monkeypatch):
    link = BoardLink(token=TOKEN)
    monkeypatch.setattr(link, "request", lambda *a, **k: (400, f"{TOKEN}\r\n\x1b[2J".encode()))
    assert not debug.perf(link)
    output = capsys.readouterr().out
    assert TOKEN not in output and "\x1b" not in output and "\r" not in output
    for rate in (float("nan"), float("inf"), "bad", True):
        assert "— fps" in debug.format_perf({"frames": {"fps": rate}})


def test_atomic_writer_and_lock_leave_symlink_targets_untouched(tmp_path):
    dest = tmp_path / "private" / "state.json"
    atomic_write_text(dest, "initial")
    fixed_temp = dest.with_suffix(".tmp")
    fixed_temp.write_text("unrelated file")
    atomic_write_bytes(dest, b"updated")
    assert dest.read_bytes() == b"updated" and fixed_temp.read_text() == "unrelated file"
    if os.name == "posix":
        assert stat.S_IMODE(dest.stat().st_mode) == 0o600
        assert stat.S_IMODE(dest.parent.stat().st_mode) == 0o700
    lock = tmp_path / "companion.lock"
    try:
        lock.symlink_to(dest)
    except OSError:
        pytest.skip("creating symlinks needs a separate privilege")
    with pytest.raises(OSError, match="symlink"):
        InstanceLock(lock).acquire()
    assert dest.read_bytes() == b"updated"


@pytest.mark.parametrize("control", ["\r", "\n", "\x00"])
def test_systemd_values_cannot_inject_a_directive(control, monkeypatch):
    monkeypatch.setattr(autostart, "_env", lambda: {"BUREAU_CONFIG_DIR": f"hello{control}world"})
    with pytest.raises(ValueError, match="systemd"):
        autostart.SystemdUser().unit()
    monkeypatch.setattr(autostart, "_env", lambda: {"BUREAU_CONFIG_DIR": "/hello/%n"})
    assert "/hello/%%n" in autostart.SystemdUser().unit()


@pytest.mark.parametrize("flags,host", [([], "127.0.0.1"), (["--lan"], "0.0.0.0")])
def test_mock_cli_uses_bounded_capture_and_does_not_print_token(flags, host, capsys, monkeypatch):
    @asynccontextmanager
    async def serve(handler, address, port, **kwargs):
        assert address == host
        board = handler.__self__
        assert board.received.maxlen == 500 and board.binary.maxlen == 500
        yield

    async def done():
        pass

    monkeypatch.setattr(mock_board, "asyncio", SimpleNamespace(run=asyncio.run, Future=done))
    monkeypatch.setattr(mock_board.websockets, "serve", serve)
    monkeypatch.setattr(sys, "argv", ["bureau-mock-board", "--token", TOKEN, *flags])
    mock_board.main()
    assert TOKEN not in capsys.readouterr().out
