"""The mock board's update endpoints behave as firmware/main/ota.c and ota_ask.c do, so the Rust
companion's tests (companion-rs, tests/mock_board.rs) and the Python client are held to the same
board. Each test drives the mock with the Python client (`bureau.ota`), which is known good."""

import hashlib

import pytest
import websockets

from bureau import ota, protocol
from bureau.board import BoardLink
from bureau.protocol import Message
from bureau.tools.mock_board import DESC_END, MockBoard, MockOta, make_identity, server_context

TOKEN = "t" * 64


def image(version: str, size: int = 4096) -> bytes:
    data = bytearray(size)
    data[0] = ota.ESP_IMAGE_MAGIC
    data[32:36] = (0xABCD5432).to_bytes(4, "little")
    data[48:48 + len(version)] = version.encode()
    return bytes(data)


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


@pytest.fixture
def board_id(tmp_path):
    crt, key = make_identity(tmp_path / "board", "board", "bureau")
    return crt.read_text(), crt, key


def start(board_id, **knobs):
    pem, crt, key = board_id
    board = MockBoard(TOKEN, quiet=True)
    board.firmware = "0.3.17"
    mock = MockOta(board, **knobs)
    server = mock.serve("127.0.0.1", 0, server_context(crt, key))
    link = BoardLink("127.0.0.1", 1, server.server_address[1], token=TOKEN, cert=pem)
    return board, mock, link, server


def ask(link, **kw):
    return ota.ask_board(link, sleep=lambda s: None, **kw)


def test_the_whole_conversation_installs_and_the_board_comes_back_on_the_new_firmware(board_id):
    board, mock, link, server = start(board_id, answer_after=2)
    im = image("0.3.18")
    asked = ask(link, version="0.3.18", computer="LAPTOP", sha256=sha(im))
    assert asked.kind == "allowed" and len(asked.grant) == 16
    assert mock.paths == ["POST /update/request", "GET /update/status", "GET /update/status"]   # allowed on the 2nd poll
    assert mock.requests[0]["x-bureau-computer"] == "LAPTOP"
    posted = ota.post_image(link, im, grant=asked.grant)
    assert posted.kind == "installed" and "restarting" in posted.message
    assert mock.installed == [{"version": "0.3.18", "sha256": sha(im)}]
    assert board.firmware == "0.3.18"
    server.shutdown()


def test_what_is_tapped_is_what_the_client_hears(board_id):
    for answer, kind in [("deny", "denied"), ("timeout", "timeout")]:
        _, mock, link, server = start(board_id, answer=answer)
        assert ask(link, version="0.3.18").kind == kind
        server.shutdown()


def test_nobody_answering_leaves_the_question_open_and_a_second_one_is_busy(board_id):
    _, mock, link, server = start(board_id, answer="never")
    link_two = link
    first = ota._call(link, "POST", "/update/request", {"X-Bureau-Version": "0.3.18"}, b"")
    assert first[0] == 200 and '"state": "asking"' in first[1]
    assert ota._call(link_two, "POST", "/update/request", {"X-Bureau-Version": "0.3.18"}, b"")[0] == 409
    assert ask(link_two, version="0.3.18").kind == "busy"
    server.shutdown()


def test_a_refusal_is_followed_by_a_cooldown_when_the_board_has_one(board_id):
    _, mock, link, server = start(board_id, answer="deny", cooldown=True)
    assert ask(link, version="0.3.18").kind == "denied"
    assert ask(link, version="0.3.18").kind == "cooldown"
    server.shutdown()


def test_a_wrong_token_is_401_and_changes_nothing(board_id):
    board, mock, link, server = start(board_id)
    bad = BoardLink("127.0.0.1", 1, link.tls_port, token="x" * 64, cert=link.cert)
    assert ota._call(bad, "POST", "/update/request", {}, b"")[0] == 401
    assert ota.post_image(bad, image("0.3.18"), grant="0123456789abcdef").kind == "rejected"
    assert mock.installed == [] and mock.requests == []
    server.shutdown()


def test_odd_headers_are_refused_before_a_question_is_opened(board_id):
    _, mock, link, server = start(board_id)
    assert ota._call(link, "POST", "/update/request", {"X-Bureau-Version": "1 2"}, b"")[0] == 400
    assert ota._call(link, "POST", "/update/request", {"X-Bureau-Sha256": "abc"}, b"")[0] == 400
    assert mock.requests == []
    server.shutdown()


def test_a_grant_works_once_and_only_for_its_own_question(board_id):
    _, mock, link, server = start(board_id)
    im = image("0.3.18")
    grant = ask(link, version="0.3.18", sha256=sha(im)).grant
    assert ota.post_image(link, im, grant="f" * 16).kind == "rejected"
    assert ota.post_image(link, im, grant=grant).kind == "installed"
    again = ota.post_image(link, im, grant=grant)
    assert again.kind == "rejected" and "not allowed on the board" in again.message
    server.shutdown()


def test_a_grant_that_was_denied_or_never_answered_takes_no_image(board_id):
    for answer in ("deny", "never"):
        _, mock, link, server = start(board_id, answer=answer)
        r = ota._call(link, "POST", "/update/request", {}, b"")
        grant = __import__("json").loads(r[1])["id"]
        refused = ota.post_image(link, image("0.3.18"), grant=grant)
        assert refused.kind == "rejected" and "not allowed on the board" in refused.message
        assert mock.installed == []
        server.shutdown()


def test_the_image_must_be_the_one_that_was_approved(board_id):
    _, mock, link, server = start(board_id)
    im = image("0.3.18")
    grant = ask(link, version="0.3.18", sha256=sha(im)).grant
    other_version = ota.post_image(link, image("0.3.19"), grant=grant)
    assert other_version.kind == "rejected" and "differs from the approved version" in other_version.message
    grant = ask(link, version="0.3.18", sha256=sha(im)).grant
    other_bytes = ota.post_image(link, image("0.3.18", 8192), grant=grant)
    assert other_bytes.kind == "rejected" and "SHA-256 differs" in other_bytes.message
    assert mock.installed == []
    server.shutdown()


def test_a_downgrade_needs_the_person_to_approve_it_on_the_board(board_id):
    board, mock, link, server = start(board_id)
    old = image("0.3.10")
    grant = ask(link, version="0.3.10").grant
    refused = ota.post_image(link, old, grant=grant)
    assert refused.kind == "rejected" and "older than this firmware" in refused.message
    forced = ask(link, version="0.3.10", force=True).grant
    assert ota.post_image(link, old, grant=forced, force=True).kind == "installed"
    assert board.firmware == "0.3.10"
    # --force on an upload whose grant didn't ask for it is refused whatever the image is.
    grant = ask(link, version="0.3.20").grant
    no = ota.post_image(link, image("0.3.20"), grant=grant, force=True)
    assert no.kind == "rejected" and "downgrade was not approved" in no.message
    server.shutdown()


def test_images_that_cannot_be_firmware_are_refused(board_id):
    _, mock, link, server = start(board_id, confirm=False, slot_bytes=10_000)
    assert ota.post_image(link, b"\xe9" * 100).kind == "rejected"             # too small to have a descriptor
    assert ota.post_image(link, image("0.3.18", 20_000)).kind == "rejected"   # bigger than the slot
    junk = b"MZ" + b"\0" * 5000
    bad = ota.post_image(link, junk)
    assert bad.kind == "rejected" and "not a valid firmware image" in bad.message
    assert mock.installed == []
    assert DESC_END == 288
    server.shutdown()


def test_with_confirmation_off_the_image_is_taken_without_a_grant(board_id):
    board, mock, link, server = start(board_id, confirm=False)
    asked = ask(link, version="0.3.18")
    assert asked.kind == "allowed"                       # the board allows at once
    assert ota.post_image(link, image("0.3.18")).kind == "installed"
    assert board.firmware == "0.3.18"
    server.shutdown()


def test_an_older_companion_that_never_asks_waits_on_the_boards_question(board_id):
    _, mock, link, server = start(board_id, answer="deny")
    refused = ota.post_image(link, image("0.3.18"))
    assert refused.kind == "rejected" and "refused on the board" in refused.message
    server.shutdown()
    board, mock, link, server = start(board_id, answer="allow")
    assert ota.post_image(link, image("0.3.18")).kind == "installed"
    server.shutdown()


def test_firmware_from_before_the_question_answers_404_to_it(board_id):
    board, mock, link, server = start(board_id, legacy=True, confirm=False)
    assert ask(link, version="0.3.18").kind == "unsupported"
    assert ota.post_image(link, image("0.3.18")).kind == "installed"
    server.shutdown()


def test_a_new_firmware_that_cannot_join_wifi_leaves_the_board_on_the_old_one(board_id):
    board, mock, link, server = start(board_id, rollback=True)
    grant = ask(link, version="0.3.18").grant
    assert ota.post_image(link, image("0.3.18"), grant=grant).kind == "installed"   # the upload was taken...
    assert mock.installed[0]["version"] == "0.3.18"
    assert board.firmware == "0.3.17"                                              # ...and then it rolled back
    server.shutdown()


async def test_welcome_names_the_firmware_the_board_runs():
    board = MockBoard("t", quiet=True)
    board.firmware = "0.3.18"
    server = await websockets.serve(board.handler, "127.0.0.1", 0)
    port = server.sockets[0].getsockname()[1]
    async with websockets.connect(f"ws://127.0.0.1:{port}") as ws:
        await ws.send(Message("hello", {"token": "t", "companion": {"name": "test"}}).encode())
        welcome = protocol.decode(await ws.recv())
    assert welcome.type == "welcome" and welcome.data["firmware"] == "0.3.18"
    server.close()
