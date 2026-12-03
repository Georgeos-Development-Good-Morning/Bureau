"""Pairing (`bureau pair`, against the mock board) and autostart (`bureau autostart`)."""

import asyncio
import plistlib
import re
import socket
import struct

import pytest
import websockets

from bureau.board import BoardLink
from bureau import autostart, pairing, providers
from bureau.app import AuthError, Companion
from bureau.config import Config
from bureau.tools.mock_board import MockBoard


async def _serve(board):
    server = await websockets.serve(board.handler, "127.0.0.1", 0)
    return server, server.sockets[0].getsockname()[1]


# ---- the exchange ---------------------------------------------------------------------------
async def test_pair_then_sign_in_with_the_new_token():
    board = MockBoard("old-token", quiet=True)
    board.pair_code = "482913"
    server, port = await _serve(board)
    try:
        token = await pairing.request_token(BoardLink("127.0.0.1", port), "482913", "laptop", "0.1.0", "linux")
        assert re.fullmatch(r"[0-9a-f]{64}", token)
        assert board.token == token and board.paired == ["laptop"]
        assert board.pair_code is None  # single use
        # The companion signs in with it like with any token.
        task = asyncio.create_task(Companion(Config(host="127.0.0.1", port=port, token=token),
                                             providers.load()).run(once=True))
        await asyncio.sleep(1.5)
        task.cancel()
        assert board.hello is not None and board.hello.data["token"] == token
        # The old shared token no longer works on the mock (pairing replaced it).
        with pytest.raises(AuthError):
            await asyncio.wait_for(Companion(Config(host="127.0.0.1", port=port, token="old-token"),
                                             providers.load()).run(once=True), 5)
    finally:
        server.close()


async def test_pair_refusals():
    board = MockBoard("t", quiet=True)
    server, port = await _serve(board)
    try:
        with pytest.raises(pairing.PairError) as e:   # no code on screen
            await pairing.request_token(BoardLink("127.0.0.1", port), "123456", "pc", "0", "linux")
        assert e.value.code == "pair_closed"
        board.pair_code = "123456"
        for _ in range(4):
            with pytest.raises(pairing.PairError) as e:
                await pairing.request_token(BoardLink("127.0.0.1", port), "000000", "pc", "0", "linux")
            assert e.value.code == "bad_code"
        with pytest.raises(pairing.PairError) as e:   # the fifth wrong code burns it
            await pairing.request_token(BoardLink("127.0.0.1", port), "000001", "pc", "0", "linux")
        assert e.value.code == "pair_locked"
        with pytest.raises(pairing.PairError) as e:   # even the right one now
            await pairing.request_token(BoardLink("127.0.0.1", port), "123456", "pc", "0", "linux")
        assert e.value.code == "pair_locked"
        assert "wait" in str(e.value).lower()
        with pytest.raises(pairing.PairError):        # never sent: not six digits
            await pairing.request_token(BoardLink("127.0.0.1", port), "12345", "pc", "0", "linux")
    finally:
        server.close()


def test_pair_message_shape():
    m = pairing.pair_message("012345", "laptop", "0.1.0", "macos")
    assert m == ('{"v":1,"type":"pair","data":{"code":"012345",'
                 '"companion":{"name":"laptop","version":"0.1.0","os":"macos"}}}')


def test_pair_command(monkeypatch):
    """`bureau pair` end to end, with the mock board standing in for mDNS and the keychain."""
    saved = []
    board = MockBoard("t", quiet=True)
    board.pair_code = "777111"
    out = []

    async def main():
        server, port = await _serve(board)
        try:
            found = [pairing.Board("Bureau", "bureau.local", port, "127.0.0.1")]
            answers = iter(["777 111"])   # spaces are fine
            return await asyncio.to_thread(
                pairing.run, None, None, "bureau.local", 80, "test-pc",
                ask=lambda _p: next(answers), save=saved.append, find=lambda: found, out=out.append,
                cfg_tls_port=0, plaintext=True)
        finally:
            server.close()

    assert asyncio.run(main()) == 0
    assert saved == [board.token] and board.paired == ["test-pc"]
    assert not any(board.token in line for line in out)   # the token is never printed


def test_pair_command_rejects_a_bad_code_before_connecting():
    out = []
    rc = pairing.run("127.0.0.1", 1, "bureau.local", 80, "pc", ask=lambda _p: "12ab56",
                     save=lambda t: pytest.fail("saved"), find=lambda: pytest.fail("searched"), out=out.append,
                     cfg_tls_port=0, plaintext=True)
    assert rc == 2


def test_pair_command_reports_an_unreachable_board():
    out = []
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]   # nothing listens here once closed
    rc = pairing.run("127.0.0.1", port, "bureau.local", 80, "pc", ask=lambda _p: "123456",
                     save=lambda t: pytest.fail("saved"), out=out.append, cfg_tls_port=0, plaintext=True)
    assert rc == 1 and "couldn't reach" in out[-1]


# ---- mDNS ----------------------------------------------------------------------------------
def _name(n: str) -> bytes:
    return b"".join(bytes([len(p)]) + p.encode() for p in n.split(".")) + b"\0"


def _response() -> bytes:
    """What an ESP-IDF mdns responder sends: PTR, SRV (with a compressed name) and A."""
    hdr = struct.pack("!HHHHHH", 0, 0x8400, 0, 1, 0, 2)
    service = _name("_bureau._tcp.local")
    ptr_name_at = 12
    inst = b"\x06Bureau" + struct.pack("!H", 0xC000 | ptr_name_at)   # "Bureau." + pointer to service
    ptr = service + struct.pack("!HHIH", 12, 1, 120, len(inst)) + inst
    inst_at = 12 + len(service) + 10
    srv_rdata = struct.pack("!HHH", 0, 0, 80) + _name("bureau.local")
    srv = struct.pack("!H", 0xC000 | inst_at) + struct.pack("!HHIH", 33, 0x8001, 120, len(srv_rdata)) + srv_rdata
    a = _name("bureau.local") + struct.pack("!HHIH", 1, 0x8001, 120, 4) + socket.inet_aton("192.168.1.42")
    return hdr + ptr + srv + a


def test_mdns_query_and_parse():
    q = pairing.build_query(txid=7)
    assert q[:12] == struct.pack("!HHHHHH", 7, 0, 1, 0, 0, 0)
    assert q[12:] == _name("_bureau._tcp.local") + struct.pack("!HH", 12, 0x8001)
    recs = pairing.parse_records(_response())
    assert ("_bureau._tcp.local", 12, "Bureau._bureau._tcp.local") in recs
    assert ("bureau.local", 1, "192.168.1.42") in recs
    boards = pairing.boards_from(recs)
    assert boards == [pairing.Board("Bureau", "bureau.local", 80, "192.168.1.42")]


@pytest.mark.parametrize("packet", [
    b"", b"\0" * 11,
    struct.pack("!HHHHHH", 0, 0, 0, 1, 0, 0) + b"\x03abc\0",            # a query, not an answer
    struct.pack("!HHHHHH", 0, 0x8400, 0, 1, 0, 0) + b"\xc0\x0c",        # pointer to itself
    struct.pack("!HHHHHH", 0, 0x8400, 0, 1, 0, 0) + b"\x3fabc",         # label past the end
    struct.pack("!HHHHHH", 0, 0x8400, 0, 5, 0, 0) + b"\0" + b"\0" * 3,   # truncated record
    struct.pack("!HHHHHH", 0, 0x8400, 0, 1, 0, 0) + b"\x80",            # reserved label type
])
def test_mdns_malformed_packets_are_ignored(packet):
    assert pairing.parse_records(packet) == []
    assert pairing.boards_from(pairing.parse_records(packet)) == []


def test_mdns_fuzz_never_raises():
    import random

    good = _response()
    rnd = random.Random(5)
    for _ in range(3000):
        b = bytearray(good)
        for _ in range(rnd.randint(1, 6)):
            b[rnd.randrange(len(b))] = rnd.randrange(256)
        pairing.boards_from(pairing.parse_records(bytes(b[: rnd.randint(0, len(b))])))


# ---- autostart ---------------------------------------------------------------------------------
class Calls:
    def __init__(self, rc=0):
        self.cmds, self.rc = [], rc

    def __call__(self, cmd):
        self.cmds.append(cmd)
        return self.rc(cmd) if callable(self.rc) else self.rc


def test_macos_launch_agent(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path / "cfg"))
    calls = Calls()
    item = autostart.MacLaunchAgent(home=tmp_path, run=calls, uid=501, python="/Users/a b/.venv/bin/python")
    assert not item.status().installed
    item.enable()
    plist = plistlib.loads(item.path.read_bytes())
    assert item.path == tmp_path / "Library/LaunchAgents/com.bureau.companion.plist"
    assert plist["ProgramArguments"] == ["/Users/a b/.venv/bin/python", "-m", "bureau", "run"]
    assert plist["RunAtLoad"] is True and plist["KeepAlive"] == {"SuccessfulExit": False}
    assert plist["EnvironmentVariables"] == {"BUREAU_CONFIG_DIR": str(tmp_path / "cfg")}
    assert ["launchctl", "bootstrap", "gui/501", str(item.path)] in calls.cmds
    st = item.status()
    assert st.installed and st.running
    assert "on" in st.describe()
    item.disable()
    assert not item.path.exists()
    assert ["launchctl", "bootout", "gui/501/com.bureau.companion"] in calls.cmds
    assert item.disable() == "autostart was already off"


def test_macos_falls_back_to_launchctl_load(tmp_path, monkeypatch):
    monkeypatch.delenv("BUREAU_CONFIG_DIR", raising=False)
    calls = Calls(rc=lambda c: 1 if c[1] == "bootstrap" else 0)
    item = autostart.MacLaunchAgent(home=tmp_path, run=calls, uid=501, python="/py", log_dir=tmp_path / "logs")
    item.enable()
    assert ["launchctl", "load", "-w", str(item.path)] in calls.cmds
    assert "EnvironmentVariables" not in plistlib.loads(item.path.read_bytes())


class FakeRegistry:
    def __init__(self):
        self.value = None

    def get(self):
        return self.value

    def set(self, value):
        self.value = value

    def delete(self):
        had, self.value = self.value is not None, None
        return had


def test_windows_run_key(tmp_path):
    scripts = tmp_path / "My Venv" / "Scripts"
    scripts.mkdir(parents=True)
    (scripts / "python.exe").write_bytes(b"")
    (scripts / "pythonw.exe").write_bytes(b"")
    reg = FakeRegistry()
    item = autostart.WindowsRun(registry=reg, python=str(scripts / "python.exe"))
    assert not item.status().installed
    item.enable()
    assert reg.value == f'"{scripts / "pythonw.exe"}" -m bureau run'   # no console window, quoted path
    assert item.status().installed
    assert "removed" in item.disable() and reg.value is None
    assert item.disable() == "autostart was already off"


def test_windows_without_pythonw(tmp_path):
    exe = tmp_path / "python.exe"
    exe.write_bytes(b"")
    reg = FakeRegistry()
    autostart.WindowsRun(registry=reg, python=str(exe)).enable()
    assert reg.value == f"{exe} -m bureau run"


def test_linux_systemd_user_unit(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_CONFIG_DIR", "/home/a b/bureau cfg")
    calls = Calls()
    item = autostart.SystemdUser(config_home=tmp_path, run=calls, python="/home/a b/.venv/bin/python")
    assert not item.status().installed
    msg = item.enable()
    assert "installed" in msg
    unit = item.path.read_text()
    assert item.path == tmp_path / "systemd/user/bureau.service"
    assert 'ExecStart="/home/a b/.venv/bin/python" -m bureau run' in unit
    assert 'Environment="BUREAU_CONFIG_DIR=/home/a b/bureau cfg"' in unit
    assert "WantedBy=default.target" in unit and "Restart=on-failure" in unit
    assert ["systemctl", "--user", "enable", "--now", "bureau.service"] in calls.cmds
    assert item.status().installed and item.status().running
    item.disable()
    assert not item.path.exists()
    assert ["systemctl", "--user", "disable", "--now", "bureau.service"] in calls.cmds


def test_linux_reports_systemctl_failure(tmp_path, monkeypatch):
    monkeypatch.delenv("BUREAU_CONFIG_DIR", raising=False)
    item = autostart.SystemdUser(config_home=tmp_path, run=Calls(rc=1), python="/py")
    assert "failed" in item.enable()
    assert "Environment=" not in item.path.read_text()
    st = item.status()
    assert st.installed and st.running is False


def test_autostart_command(tmp_path, monkeypatch):
    out = []
    item = autostart.SystemdUser(config_home=tmp_path, run=Calls(), python="/py")
    assert autostart.main(enable=True, out=out.append, item=item) == 0
    assert out[-1].startswith("autostart is on")
    assert autostart.main(disable=True, out=out.append, item=item) == 0
    assert out[-1].startswith("autostart is off")
    assert isinstance(autostart.for_this_os("darwin"), autostart.MacLaunchAgent)
    assert isinstance(autostart.for_this_os("win32"), autostart.WindowsRun)
    assert isinstance(autostart.for_this_os("linux"), autostart.SystemdUser)


def test_cli_wiring(tmp_path, monkeypatch, capsys):
    """`bureau autostart` and `bureau pair --help` reach their modules (status only: changes nothing)."""
    from bureau.__main__ import main

    monkeypatch.setattr(autostart, "for_this_os",
                        lambda platform=None, tray=False: autostart.SystemdUser(config_home=tmp_path, run=Calls(), python="/py"))
    with pytest.raises(SystemExit) as e:
        main(["autostart", "--status"])
    assert e.value.code == 0 and "autostart is off" in capsys.readouterr().out
    with pytest.raises(SystemExit) as e:
        main(["pair", "--help"])
    assert e.value.code == 0 and "--name" in capsys.readouterr().out


def test_ota_recognises_signed_images():
    from bureau.ota import is_signed

    body = bytes([0xE9]) + bytes(4095) * 1
    assert not is_signed(body)
    signed = body + bytes([0xE7, 0x02]) + b"\xff" * 4094
    assert is_signed(signed)
    assert not is_signed(signed[:-1])
    assert not is_signed(body + bytes([0xE7, 0x01]) + b"\xff" * 4094)   # ECDSA V1 block: not ours


def test_pair_message_carries_the_protocol_version():
    import json
    from bureau import protocol
    assert json.loads(pairing.pair_message("012345", "pc", "0.1.0", "linux"))["v"] == protocol.VERSION


def test_pair_command_reports_a_garbled_answer(monkeypatch):
    from bureau import protocol

    async def garbled(*a, **kw):
        raise protocol.ProtocolError("not JSON: nested too deep")
    monkeypatch.setattr(pairing, "request_token", garbled)
    out = []
    rc = pairing.run("127.0.0.1", 1, "bureau.local", 80, "pc", ask=lambda _p: "123456", plaintext=True,
                     save=lambda t: pytest.fail("saved"), out=out.append)
    assert rc == 1 and "made no sense" in out[-1]
