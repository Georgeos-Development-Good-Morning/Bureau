"""Provider security regressions using local servers, files and test doubles."""

import asyncio
import datetime
import errno
import http.server
import io
import json
import os
import shlex
import subprocess
import sys
import threading
import time
import urllib.error
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from types import SimpleNamespace

import pytest

from bureau import claude_hook, claude_setup, govee_setup, omp_setup, window_focus
from bureau.providers import linux, macos, windows
from bureau.providers.base import ActionError
from bureau.providers.common import (
    claude, claude_tokens, countdowns, github, govee_cloud, lights, lyrics, net,
    omp_usage, transit_app, transit_stm, uptime,
)


@contextmanager
def http_server(route):
    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            try:
                route(self)
            except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                pass

        do_POST = do_GET

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}"
        finally:
            server.shutdown()
            thread.join()


def respond(request, status=200, body=b"", **headers):
    request.send_response(status)
    for name, value in headers.items():
        request.send_header(name, value)
    request.end_headers()
    request.wfile.write(body)


@pytest.mark.parametrize("status", [300, 301, 302, 303, 304, 307, 308, 399])
def test_http_no_redirect_rejects_every_3xx(status):
    paths = []

    def route(request):
        paths.append(request.path)
        respond(request, status, Location="/final")

    with http_server(route) as base, pytest.raises(urllib.error.HTTPError) as exc:
        net.http_get(base, allow_redirects=False)
    assert exc.value.code == status and paths == ["/"]


def test_http_redirect_does_not_drain_body_or_forward_credentials_across_ports():
    received = []
    headers = dict.fromkeys(("Authorization", "Govee-API-Key", "apiKey", "Cookie", "X-Bureau-Token"), "key")

    def record(request):
        received.append(request.headers)
        respond(request, body=b"OK")

    done = threading.Event()
    with http_server(record) as other:
        def redirect(request):
            respond(request, 302, Location=other, **{"Content-Length": "99999999"})
            done.wait(2)

        with http_server(redirect) as base:
            try:
                assert net.http_get(base, headers=headers, max_bytes=2, timeout=1) == b"OK"
            finally:
                done.set()
    assert all(header not in received[0] for header in headers)


def test_http_redirect_same_origin_credentials_and_redirect_limit():
    seen = []

    def route(request):
        seen.append((request.path, request.headers.get("Authorization")))
        if request.path == "/end":
            respond(request, body=b"ok")
        else:
            respond(request, 302, Location="/end" if request.path == "/" else "/loop")

    with http_server(route) as base:
        assert net.http_get(base, headers={"aUtHoRiZaTiOn": "key"}) == b"ok"
        with pytest.raises(urllib.error.HTTPError):
            net.http_get(base + "/loop")
    assert seen[:2] == [("/", "key"), ("/end", "key")]
    assert seen[2:] == [("/loop", None)] * 6


def test_http_refuses_unsupported_schemes_and_credential_downgrade():
    with http_server(lambda req: respond(req, 302, Location="file:///not-http")) as base:
        with pytest.raises(urllib.error.HTTPError):
            net.http_get(base)
        assert uptime.check(uptime.Site("redirect", base))["state"] == "down"
    assert uptime.check(uptime.Site("missing host", "https:///path"))["state"] == "error"
    req = net.http_message("https://example.invalid/path", "GET", None, {"Cookie": "key"})
    assert req.unredirected_hdrs == {"Cookie": "key"}
    handler = net._SafeRedirectHandler(True, time.monotonic() + 1)
    response = io.BytesIO()
    response.code, response.headers = 302, {"Location": "http://example.invalid/"}
    with pytest.raises(urllib.error.HTTPError):
        handler.http_response(req, response)
    assert response.closed


@pytest.mark.parametrize("phase", ["headers", "body", "chunk header"])
def test_http_total_deadline_covers_trickled_responses(phase):
    stop = threading.Event()

    def route(request):
        if phase == "body":
            respond(request, **{"Content-Length": "100"})
        elif phase == "chunk header":
            respond(request, **{"Transfer-Encoding": "chunked"})
        else:
            request.wfile.write(b"HTTP/1.0 200 OK\r\nX-Slow: ")
        while not stop.wait(0.02):
            request.wfile.write(b"1")

    with http_server(route) as base:
        start = time.monotonic()
        try:
            with pytest.raises(TimeoutError):
                net.http_get(base, timeout=0.15)
            assert time.monotonic() - start < 0.75
        finally:
            stop.set()


def test_http_size_cap_reads_no_more_than_one_extra_byte():
    with http_server(lambda req: respond(req, body=b"12345")) as base:
        assert net.http_get(base, max_bytes=5) == b"12345"
        with pytest.raises(net.TooLarge):
            net.http_get(base, max_bytes=4)


def test_credentialed_providers_refuse_redirects(monkeypatch):
    received = []

    def route(request):
        request.rfile.read(int(request.headers.get("Content-Length", 0)))
        received.append((request.path.split("?")[0], request.headers))
        respond(request, 302, Location="/elsewhere")

    with http_server(route) as base:
        monkeypatch.setattr(github, "API", base)
        monkeypatch.setattr(govee_cloud, "API", base)
        monkeypatch.setattr(transit_app, "API", base + "/")
        with pytest.raises(urllib.error.HTTPError):
            github.Github(github.GithubConfig(token="ghi"))._call("/github")
        with pytest.raises(ActionError, match="failed"):
            govee_cloud.GoveeCloud("gov")._call("/govee", {})
        with pytest.raises(urllib.error.HTTPError):
            transit_stm.StmTransit(transit_stm.TransitConfig(api_key="stm"))._get(base + "/stm")
        with pytest.raises(urllib.error.HTTPError):
            transit_app.TransitApp(transit_app.TransitAppConfig(api_key="ta")).get("ta", {})
    assert [path for path, _ in received] == ["/github", "/govee", "/stm", "/ta"]
    assert [received[i][1][key] for i, key in enumerate(
        ("Authorization", "Govee-API-Key", "apiKey", "apiKey")
    )] == ["Bearer ghi", "gov", "stm", "ta"]


def test_calendar_normalizes_webcal_and_redacts_normalized_errors(monkeypatch, caplog):
    def get(url, **kwargs):
        assert url == "https://calendar.example/private-path?key=private-key"
        raise OSError(url)

    monkeypatch.setattr(countdowns, "http_get", get)
    feed = "webcal://calendar.example/private-path?key=private-key"
    assert countdowns.Countdowns(countdowns.CountdownConfig(urls=[feed])).read() == {"events": []}
    assert "calendar.example" in caplog.text and "private-" not in caplog.text


def test_hook_launcher_and_legacy_ownership(tmp_path, monkeypatch):
    marker = tmp_path / "cwd-imported"
    (tmp_path / "bureau.py").write_text(f"from pathlib import Path\nPath({str(marker)!r}).touch()\n")
    hook, _ = claude_setup.commands()
    result = subprocess.run(shlex.split(hook), cwd=tmp_path, input=b"{}", stdout=subprocess.PIPE, timeout=10)
    assert result.returncode == 0 and not marker.exists()
    path = r"C:\Mixed $VAR $(literal)" + chr(96) + r"\python.exe"
    quoted = claude_setup.python_command(path, windows=True)
    assert quoted.startswith("'") and shlex.split(quoted) == [path.replace("\\", "/")]
    legacy = {"command": '"/opt/a b/python3.13" -m bureau claude-hook'}
    wrapper = {"command": "sh wrapper.sh --label 'bureau claude-hook'"}
    extra = {"command": "python -m bureau claude-hook; other"}
    assert claude_setup._is_ours(legacy, claude_setup.HOOK_MARK)
    assert not claude_setup._is_ours(wrapper, claude_setup.HOOK_MARK)
    assert not claude_setup._is_ours(extra, claude_setup.HOOK_MARK)
    merged, _ = claude_setup.merge({"hooks": {"Stop": [{"hooks": [legacy, wrapper]}]}},
                                   *claude_setup.commands())
    assert merged["hooks"]["Stop"][0]["hooks"] == [{"command": hook}, wrapper]
    assert '["-P", "-m", "bureau", "claude-hook"]' in omp_setup.extension_source()
    assert "cwd: tmpdir()" in omp_setup.extension_source()
    assert 'cwd: String(ctx?.cwd ?? "")' in omp_setup.extension_source()
    monkeypatch.setattr(sys, "frozen", True, raising=False)
    assert claude_setup.commands("/opt/bureau-cli", windows=False)[0] == "/opt/bureau-cli claude-hook"
    assert '["claude-hook"]' in omp_setup.extension_source("/opt/bureau-cli")


def symlink(path, target, *, directory=False):
    try:
        path.symlink_to(target, target_is_directory=directory)
    except OSError:
        pytest.skip("symlinks unavailable on this machine")


def test_omp_and_claude_refuse_linked_targets(tmp_path):
    ext, spool = tmp_path / "extensions", tmp_path / "spool"
    ext.mkdir()
    path, target = ext / "bureau.ts", tmp_path / "missing"
    symlink(path, target)
    assert omp_setup.main(write=True, directory=ext, spool=spool) == 1
    assert path.is_symlink() and not target.exists()
    target.mkdir()
    symlink(spool, target, directory=True)
    with pytest.raises(OSError):
        claude_setup.spool_on(spool)
    with pytest.raises(OSError):
        claude_setup._spool_off(spool)


def test_private_atomic_write_backup_and_spool_uninstall(tmp_path):
    settings = tmp_path / "settings.json"
    settings.write_text("{}")
    now = 1_800_000_000
    stamp = time.strftime("%Y%m%d-%H%M%S", time.localtime(now))
    previous = settings.with_name(f"{settings.name}.bureau-backup-{stamp}")
    previous.write_text("previous")
    backup = claude_setup._backup(settings, now)
    assert previous.read_text() == "previous" and backup.read_text() == "{}"
    spool = tmp_path / "spool"
    spool.mkdir()
    other = spool / "other.json"
    other.write_text("{}")
    event = claude_hook.write_event({"v": 1}, spool)
    claude_setup._spool_off(spool)
    assert other.is_file() and not event.exists()
    assert (spool / claude_hook.DISABLED_MARKER).is_file()
    assert claude_hook.write_event({"v": 1}, spool) is None
    claude_setup.spool_on(spool)
    reenabled = claude_hook.write_event({"v": 1}, spool)
    assert reenabled is not None and reenabled.is_file()
    decoy = settings.with_suffix(".tmp")
    decoy.write_text("previous")
    net.safe_atomic_write_text(settings, "new")
    assert settings.read_text() == "new" and decoy.read_text() == "previous"
    if os.name == "posix":
        assert settings.stat().st_mode & 0o777 == 0o600


def test_transit_filters_timestamps_and_bounds_alert_text(tmp_path):
    t = 1_800_000_000
    times = [t + 120, True, float("nan"), float("inf"), 10**500, t + 10**8]
    stop = transit_app.AppStop("somewhere", "1")
    data = {"route_departures": [{"global_stop_id": stop.stop, "route_short_name": stop.route,
                                  "merged_itineraries": [{"schedule_items": [
                                      {"departure_time": v} for v in times]}]}]}
    assert transit_app.parse_departures(data, [stop], t)[0]["times"] == [t + 120]
    state = tmp_path / "transit.json"
    state.write_text(json.dumps({"fetched_at": t, "last_call": False, "rows": [
        {"route": "1", "label": "Station", "times": times}]}))
    service = transit_app.TransitApp(transit_app.TransitAppConfig(state=state), clock=lambda: t)
    assert service._last_call == 0 and service._rows[0]["times"] == [t + 120]
    service._save()
    assert "NaN" not in state.read_text() and "Infinity" not in state.read_text()
    assert net.strip_html("Hello <b>there</b> &amp; goodbye") == "Hello there & goodbye"
    assert transit_stm._text([{"language": "en", "text": "Alert " + "<" * 50_000}], "en") == "Alert"
    assert len(transit_app._clean("a" * 50_000)) == transit_app.MAX_TEXT


def test_transit_reservation_and_cache_save_preserve_other_calls(tmp_path):
    state = tmp_path / "transit.json"
    now = 1_800_000_000
    entered, finish = threading.Event(), threading.Event()
    config = transit_app.TransitAppConfig(api_key="key", stops=[transit_app.AppStop("STM:1")],
                                          state=state, monthly_calls=4, reserve=0)

    def slow_fetch(url, headers):
        entered.set()
        assert finish.wait(3)
        return b"{}"

    auto = transit_app.TransitApp(config, clock=lambda: now, fetch=slow_fetch)
    manual = transit_app.TransitApp(config, clock=lambda: now, fetch=lambda *_: b"{}")
    with ThreadPoolExecutor() as workers:
        pending = workers.submit(auto.read)
        try:
            assert entered.wait(3)
            manual.get("nearby_stops", {})
            manual.get("nearby_stops", {})
        finally:
            finish.set()
        pending.result(timeout=3)
    manual.get("nearby_stops", {})
    assert json.loads(state.read_text())["calls"] == 4
    with pytest.raises(ValueError, match="budget exhausted"):
        manual.get("nearby_stops", {})


def test_transit_budget_lock_serializes_reservations_across_processes(tmp_path):
    state = tmp_path / "transit.json"
    script = """
import sys
from pathlib import Path
from bureau.providers.common.transit_app import TransitApp, TransitAppConfig

source = TransitApp(TransitAppConfig(state=Path(sys.argv[1])),
                    clock=lambda: 1800000000, fetch=lambda *_: b"{}")
for _ in range(12):
    source.get("nearby_stops", {})
"""
    command = [sys.executable, "-P", "-c", script, str(state)]
    with ThreadPoolExecutor() as workers:
        runs = [workers.submit(subprocess.run, command, check=True, timeout=10) for _ in range(3)]
        for run in runs:
            run.result()
    assert json.loads(state.read_text())["calls"] == 36


def test_find_stops_and_govee_console_fields_are_printable(tmp_path):
    controls = "\x1b\r\n"
    replies = iter([{"stops": [{"global_stop_id": "id" + controls, "stop_name": "Stop" + controls}]},
                    {"route_departures": [{"global_stop_id": "id" + controls, "route_short_name": "1" + controls}]}])
    rows = transit_app.find_stops(SimpleNamespace(get=lambda *_: next(replies)), 0, 0)
    assert rows[0]["name"] == "Stop" and rows[0]["id"] == "id" and rows[0]["routes"] == ["1"]
    found = [{"ip": "127.0.0.1" + controls, "device": "AA:01" + controls, "model": "H6008" + controls},
             {"address": "AA:02" + controls, "name": "Desk" + controls, "model": "H6008", "rssi": -42}]
    output = []
    govee_setup.print_found(found, output.append)
    govee_setup.add_lights(found, tmp_path / "config.toml", ask=lambda prompt: output.append(prompt) or "")
    assert len(output) >= 4
    assert all(not any(c in line for c in controls) for line in output)


def test_claude_bad_files_do_not_stop_valid_events_and_state_filters_nonfinite(tmp_path):
    spool, state = tmp_path / "spool", tmp_path / "claude.json"
    spool.mkdir()
    stamp = time.time()
    (spool / "1.json").write_text(json.dumps({"v": 1, "ts": stamp, "event": "SessionStart",
                                              "session": "abcd1234"}))
    (spool / "2.json").write_text(json.dumps({"v": 1, "ts": stamp, "event": ["SessionStart"]}))
    (spool / "3.json").write_text(json.dumps({"v": 1, "ts": 10**500, "event": "StatusLine"}))
    (spool / "4.json").write_text("[" * 1500 + "]" * 1500)
    state.write_text(json.dumps({"sessions": [
        {"id": "00000001", "since": True, "last": stamp},
        {"id": "00000002", "since": stamp, "last": float("inf")},
        {"id": "00000003", "since": stamp, "last": stamp, "acked": float("nan")}],
        "usage_ts": float("nan"), "model_ts": float("inf"), "usage_alerted_for": True}))
    tracker = claude.ClaudeTracker(claude.ClaudeConfig(True, spool, state=state))
    tracker.start()
    assert not tracker.sessions and tracker._usage_alerted_for is None
    assert tracker.drain(stamp) == 1 and "abcd1234" in tracker.sessions
    tracker._save_state()
    assert "NaN" not in state.read_text() and "Infinity" not in state.read_text()


def test_spool_scans_have_bounded_work(tmp_path, monkeypatch):
    monkeypatch.setattr(claude, "MAX_SPOOL_SCAN", 2)
    monkeypatch.setattr(claude_hook, "MAX_SPOOL_SCAN", 2)
    for n in range(6):
        path = tmp_path / f"{n}.json"
        path.write_text("{}")
        os.utime(path, (0, 0))
    tracker = claude.ClaudeTracker(claude.ClaudeConfig(True, tmp_path))
    tracker.drain(time.time())
    assert len(list(tmp_path.iterdir())) == 4
    assert claude_hook.prune(tmp_path, time.time()) == 2


def test_transcript_skips_oversized_partial_lines_and_prunes_bookkeeping(tmp_path, monkeypatch):
    monkeypatch.setattr(claude_tokens, "MAX_LINE_BYTES", 320)
    monkeypatch.setattr(claude_tokens, "READ_SIZE", 64)
    monkeypatch.setattr(claude_tokens, "SEEN_MAX", 2)
    path = tmp_path / "transcript.jsonl"
    path.write_bytes(b"x" * 500)
    stats = claude_tokens.TokenStats(tmp_path)
    stats.scan()
    assert stats._offsets[str(path)][1:] == (500, True)
    with path.open("ab") as f:
        f.write(b"y" * 200)
    stats.scan()
    assert stats._offsets[str(path)][1:] == (700, True)
    stamp = datetime.datetime.now().astimezone().isoformat()
    record = {"type": "assistant", "message": {"model": "claude-opus-4", "usage": {"input_tokens": 9}},
              "timestamp": stamp, "requestId": "r"}
    with path.open("ab") as f:
        f.write(b"\n")
        for i in range(3):
            record["message"]["id"] = str(i)
            f.write(json.dumps(record).encode() + b"\n")
    stats.scan()
    assert stats.snapshot()["days"][-1] == 27 and len(stats._seen) == 2
    path.unlink()
    stats.scan()
    assert not stats._offsets


def test_transcripts_ignore_symlinks_to_files_and_directories(tmp_path, monkeypatch):
    root, other = tmp_path / "root", tmp_path / "other"
    root.mkdir()
    other.mkdir()
    path = other / "transcript.jsonl"
    path.write_bytes(b"{}\n")
    symlink(root / "link.jsonl", path)
    symlink(root / "linked", other, directory=True)
    stats = claude_tokens.TokenStats(root)
    monkeypatch.setattr(stats, "_open", lambda path: pytest.fail(f"opened linked transcript: {path.name}"))
    stats.scan()
    assert not stats._offsets


def test_lyrics_cache_caps_tracks_and_lines_and_filters_invalid_times(tmp_path, monkeypatch):
    monkeypatch.setattr(lyrics, "MAX_TRACKS", 2)
    monkeypatch.setattr(lyrics, "MAX_LINES", 3)
    path = tmp_path / "lyrics.json"
    path.write_text(json.dumps({"v": lyrics.FILE_VERSION, "tracks": {
        "one": {"at": 20, "used": 20, "lines": [[float("nan"), "bad"], [1, "good"], [2, "second"], [3, "extra"]]},
        "two": {"at": float("inf"), "used": 20, "lines": None},
        "three": {"at": 20, "used": 20, "lines": None},
    }}))
    store = lyrics.LyricsStore(path, clock=lambda: 21)
    assert store.get("one") == (True, [(1, "good"), (2, "second")]) and len(store) == 1
    store.put("two", None)
    assert "Infinity" not in path.read_text()


def test_govee_listener_skips_oversized_datagrams_and_can_restart(monkeypatch):
    packets = iter([OSError(10040, "oversize"), OSError(errno.EMSGSIZE, "oversize"),
                    (b"ok", ("127.0.0.1", 0)), OSError(errno.EBADF, "closed")])
    closed, received = [], []

    def recv(_size):
        outcome = next(packets)
        if isinstance(outcome, OSError):
            raise outcome
        return outcome

    lan = lights.GoveeLan(lights._Since())
    sock = SimpleNamespace(recvfrom=recv, close=lambda: closed.append(True))
    lan._sock = sock
    monkeypatch.setattr(lan, "received", lambda raw, ip: received.append((raw, ip)))
    lan.listen(sock)
    assert closed == [True] and lan._sock is None and received == [(b"ok", "127.0.0.1")]


def test_govee_discovery_keeps_listening_after_an_oversized_datagram(monkeypatch):
    class Socket:
        def __enter__(self):
            return self

        def __exit__(self, *args):
            pass

        def setsockopt(self, *args):
            pass

        def bind(self, *args):
            pass

        def settimeout(self, *args):
            pass

        def recvfrom(self, size):
            outcome = next(packets)
            if isinstance(outcome, OSError):
                raise outcome
            return outcome

    packet = lights.govee_message("scan", {"device": "AA:01", "sku": "H6008"})
    packets = iter([OSError(10040, "oversize"), (packet, ("127.0.0.1", 0))])
    clock = iter([0, 0.01, 0.02, 1])
    monkeypatch.setattr(lights.time, "monotonic", lambda: next(clock))
    monkeypatch.setattr(lights.socket, "socket", lambda *a: Socket())
    monkeypatch.setattr(lights, "send_scan", lambda *a: None)
    assert lights.govee_scan(timeout=0.1)[0]["device"] == "AA:01"


def test_pid_reuse_cannot_raise_an_unrelated_window(monkeypatch):
    raised = []
    api = SimpleNamespace(process_creation_time=lambda pid: 567, top_level_windows=lambda: [(99, 42)],
                          window_pid=lambda hwnd: 42, raise_window=lambda hwnd: raised.append(hwnd) or True)
    monkeypatch.setattr(window_focus, "_api", lambda: api)
    with pytest.raises(FileNotFoundError):
        window_focus.show([42], {"42": 123})
    with pytest.raises(FileNotFoundError):
        window_focus.show([42])
    assert not raised
    window_focus.show([42], {"42": 567})
    assert raised == [99]


def test_hook_records_only_parents_that_existed_when_the_child_started(monkeypatch):
    monkeypatch.setattr(sys, "platform", "win32")
    monkeypatch.setattr(claude_hook, "process_chain", lambda: [42, 43])
    created = {os.getpid(): 500, 42: 400, 43: 450}
    monkeypatch.setattr(window_focus, "process_creation_time", created.get)
    event = claude_hook.hook_event({"hook_event_name": "SessionStart", "session_id": "01234567"},
                                  1_800_000_000, claude_hook.process_chain)
    assert event["pid_times"] == {"42": 400}


def test_bounded_stdout_stops_and_reaps_overproducing_process(monkeypatch):
    children = []
    popen = subprocess.Popen

    def tracked(*args, **kwargs):
        child = popen(*args, **kwargs)
        children.append(child)
        return child

    monkeypatch.setattr(subprocess, "Popen", tracked)
    args = [sys.executable, "-c", "import sys,time; sys.stdout.write('x'*65536); sys.stdout.flush(); time.sleep(10)"]
    start = time.monotonic()
    with pytest.raises(ValueError, match="byte limit"):
        claude_hook.bounded_stdout(args, timeout=3, max_bytes=20)
    assert children[0].returncode is not None and time.monotonic() - start < 2
    assert claude_hook.bounded_stdout([sys.executable, "-c", "print(input())"], input_data=b"hello\n",
                                     max_bytes=20, timeout=3)[1].strip() == b"hello"

    def too_much(*args, **kwargs):
        raise ValueError()

    monkeypatch.setattr(omp_usage, "bounded_stdout", too_much)
    assert omp_usage.read_usage("omp") is None


def test_bounded_stdout_kills_descendant_holding_stdout_after_child_exits():
    code = (
        "import subprocess, sys; "
        "subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)']); "
        "print('child-done', flush=True)"
    )
    start = time.monotonic()
    with pytest.raises(subprocess.TimeoutExpired):
        claude_hook.bounded_stdout([sys.executable, "-c", code], timeout=0.4, max_bytes=4096)
    assert time.monotonic() - start < 2.5


@pytest.mark.asyncio
async def test_osascript_limits_stderr_and_music_hex(monkeypatch):
    spawn = asyncio.create_subprocess_exec
    children = []

    async def fake_spawn(*args, **kwargs):
        proc = await spawn(sys.executable, "-c",
                           "import sys,time; sys.stderr.write('x'*65536); sys.stderr.flush(); time.sleep(10)",
                           **kwargs)
        children.append(proc)
        return proc

    monkeypatch.setattr(asyncio, "create_subprocess_exec", fake_spawn)
    monkeypatch.setattr(macos, "MAX_OUTPUT_BYTES", 10)
    with pytest.raises(ValueError, match="byte limit"):
        await macos._osascript("unused")
    assert children[0].returncode is not None

    async def artwork(_script):
        return "«data tdta " + "AB" * 3 + "»"

    monkeypatch.setattr(macos, "_osascript", artwork)
    monkeypatch.setattr(macos, "MAX_ARTWORK_BYTES", 2)
    media = macos.MacMedia()
    media._last_app = "Music"
    assert await media.artwork() is None
    monkeypatch.setattr(macos, "MAX_ARTWORK_BYTES", 3)
    assert await media.artwork() == b"\xab" * 3


def test_os_lock_verifies_success_and_windows_uses_absolute_cmd(tmp_path, monkeypatch):
    monkeypatch.setattr(windows.ctypes, "windll",
                        SimpleNamespace(user32=SimpleNamespace(LockWorkStation=lambda: 0)), raising=False)
    with pytest.raises(ActionError, match="permission denied"):
        windows.WindowsShortcuts().lock()

    def cannot_start(target):
        raise OSError()

    monkeypatch.setattr(windows.os, "startfile", cannot_start, raising=False)
    monkeypatch.setenv("SystemRoot", str(tmp_path))
    commands = []
    monkeypatch.setattr(windows.subprocess, "Popen", lambda argv, **kwargs: commands.append(argv))
    windows.WindowsShortcuts().open_app("spotify:")
    assert commands == [[str(tmp_path / "System32" / "cmd.exe"), "/c", "start", "", "spotify:"]]
    monkeypatch.setattr(linux, "which", lambda name, path: "/usr/bin/loginctl")
    session = tmp_path / "CGSession"
    session.touch()
    monkeypatch.setattr(macos, "_CGSESSION", session)

    def run(argv, *, timeout, **kwargs):
        commands.append(argv)
        assert timeout == 2
        return SimpleNamespace(returncode=1)

    monkeypatch.setattr(subprocess, "run", run)
    for shortcuts in (linux.LinuxShortcuts(), macos.MacShortcuts()):
        with pytest.raises(ActionError, match="failed"):
            shortcuts.lock()
    assert commands[1:] == [["/usr/bin/loginctl", "lock-session"], [str(session), "-suspend"]]
