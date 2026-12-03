"""The tray (states, menu actions, single instance), the tray autostart command line, and
the self-update flow with mocked GitHub. Nothing here opens a folder, starts a program or
touches the network."""

import hashlib
import json
import urllib.error
from pathlib import Path

import pytest

from bureau import autostart, releases, selfupdate, tray
from bureau.single_instance import InstanceLock


# ---- states -------------------------------------------------------------------------------------
def test_state_mapping():
    colours = {tray.describe_state(s)[1] for s in ("connecting", "connected", "busy", "error")}
    assert len(colours) == 4
    assert tray.describe_state("connected", "firmware 1.2")[0] == "Connected (firmware 1.2)"
    assert "another companion" in tray.describe_state("busy", "another companion (on pc) took over the board")[0]
    # an unknown state never looks fine
    assert tray.describe_state("???")[1] == tray.STATES["error"][1]
    assert len(tray.tooltip("error", "x" * 500)) <= 127


def test_icon_renders():
    img = tray.make_icon("#2fb344", 32)
    assert img.size == (32, 32)


def test_companion_reports_state():
    from bureau import providers
    from bureau.app import BoardBusy, Companion
    from bureau.config import Config

    c = Companion(Config(), providers.load())
    seen = []
    c.on_state = lambda s, d: seen.append(s)
    c.set_state("connected", "x")
    c.set_state("connected", "x")      # unchanged: no repeat
    c.set_state("busy", BoardBusy("replaced", "pc").describe())
    assert seen == ["connected", "busy"]


# ---- single instance ----------------------------------------------------------------------------
def test_single_instance(tmp_path):
    a, b = InstanceLock(tmp_path / "c.lock"), InstanceLock(tmp_path / "c.lock")
    assert a.acquire()
    assert a.acquire()          # already ours
    assert not b.acquire()
    a.release()
    assert b.acquire()
    b.release()


def test_run_refuses_a_second_companion(tmp_path, monkeypatch):
    from bureau.__main__ import main

    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path))
    with InstanceLock() as lock:
        assert lock.acquire()
        with pytest.raises(SystemExit) as e:
            main(["run"])
    assert "already running" in str(e.value)


# ---- menu actions ---------------------------------------------------------------------------------
class FakeRunner:
    def __init__(self):
        self.calls = []

    def stop(self):
        self.calls.append("stop")

    def start(self):
        self.calls.append("start")


class FakeAutostart:
    def __init__(self, on=False):
        self.on, self.tray = on, True

    def status(self):
        return autostart.Status(self.on, None, "x")

    def enable(self):
        self.on = True
        return "on"

    def disable(self):
        self.on = False
        return "off"


@pytest.fixture
def actions(tmp_path, monkeypatch):
    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path))
    opened, spawned, quits = [], [], []
    a = tray.TrayActions(FakeRunner(), lambda: quits.append(1), opener=opened.append,
                         spawn=lambda *args, **kw: spawned.append((args, kw)),
                         autostart_item=FakeAutostart(), ask=lambda q: True, notify_msg=lambda m: None)
    a.opened, a.spawned, a.quits = opened, spawned, quits
    return a


def test_open_folder_and_edit_config(actions, tmp_path):
    actions.open_folder()
    actions.edit_config()
    assert actions.opened[0] == tmp_path
    assert actions.opened[1] == tmp_path / "config.toml" and (tmp_path / "config.toml").exists()


def test_restart_stops_then_starts(actions):
    actions.restart()
    assert actions.runner.calls == ["stop", "start"]


def test_pair_is_an_argv_list_without_a_shell(actions):
    actions.pair()
    (argv,), kw = actions.spawned[0]
    assert isinstance(argv, list) and argv[-1] == "pair" and "shell" not in kw


def test_toggle_autostart(actions):
    assert not actions.autostart_on()
    actions.toggle_autostart()
    assert actions.autostart_on()
    actions.toggle_autostart()
    assert not actions.autostart_on()


# ---- autostart command line ---------------------------------------------------------------------
def test_autostart_tray_command(monkeypatch):
    monkeypatch.setattr(autostart.sys, "frozen", False, raising=False)
    assert autostart.command("py", tray=True) == ["py", "-m", "bureau", "tray"]
    assert autostart.command("py") == ["py", "-m", "bureau", "run"]
    reg = type("R", (), {"set": lambda s, v: setattr(s, "v", v), "get": lambda s: None, "delete": lambda s: True})()
    autostart.WindowsRun(reg, python=r"C:\Py\python.exe", tray=True).enable()
    assert reg.v.endswith("-m bureau tray")


def test_autostart_frozen_uses_the_windowed_exe(monkeypatch):
    monkeypatch.setattr(autostart.sys, "frozen", True, raising=False)
    monkeypatch.setattr(autostart.sys, "executable", r"C:\Apps\Bureau\bureau-cli.exe")
    assert Path(autostart.command(tray=True)[0]).name == "Bureau.exe"
    assert autostart.command(tray=True)[1:] == []


def test_autostart_main_flag_chooses_tray(monkeypatch):
    seen = []
    monkeypatch.setattr(autostart, "for_this_os", lambda platform=None, tray=False: seen.append(tray) or FakeAutostart())
    autostart.main(enable=True, out=lambda s: None, tray=True)
    autostart.main(enable=True, out=lambda s: None, tray=False)
    assert seen == [True, False]


# ---- self-update ----------------------------------------------------------------------------------
PAYLOAD = b"installer bytes"
SHA = hashlib.sha256(PAYLOAD).hexdigest()


def release(tag="v9.0.0", asset="Bureau-Setup-9.0.0.exe", digest=True, **extra):
    r = {"tag_name": tag, "html_url": "https://github.com/x/y/releases/tag/" + tag, "body": "",
         "assets": [{"name": asset, "browser_download_url": "https://github.com/x/y/releases/download/" + asset,
                     **({"digest": "sha256:" + SHA} if digest else {})}]}
    r.update(extra)
    return r


def fetcher(*rels):
    """A `get` answering the releases list with `rels`, newest first."""
    return lambda url, headers=None, **kw: json.dumps(list(rels)).encode()


def http_error(code):
    def fetch(url, headers=None, **kw):
        raise urllib.error.HTTPError(url, code, "x", {}, None)
    return fetch


def test_check_newer_same_older_skipped():
    assert selfupdate.check(fetcher(release()), "0.1.0", {}, "a/b").version == "9.0.0"
    assert selfupdate.check(fetcher(release(tag="v0.1.0")), "0.1.0", {}, "a/b") is None
    assert selfupdate.check(fetcher(release(tag="v0.0.1")), "0.1.0", {}, "a/b") is None
    assert selfupdate.check(fetcher(release()), "0.1.0", {"skipped": "9.0.0"}, "a/b") is None


def test_check_no_release_no_asset_draft():
    assert selfupdate.check(http_error(404), "0.1.0", {}, "a/b") is None
    assert selfupdate.check(fetcher(release(asset="notes.txt")), "0.1.0", {}, "a/b") is None
    assert selfupdate.check(fetcher(release(draft=True)), "0.1.0", {}, "a/b") is None
    assert selfupdate.check(fetcher(release(prerelease=True)), "0.1.0", {}, "a/b") is None
    with pytest.raises(selfupdate.UpdateError):
        selfupdate.check(http_error(500), "0.1.0", {}, "a/b")
    with pytest.raises(selfupdate.UpdateError, match="owner/name"):      # a bad repo is said, not defaulted
        selfupdate.check(fetcher(release()), "0.1.0", {}, "evil/../x y")
    with pytest.raises(selfupdate.UpdateError, match="reach GitHub"):
        selfupdate.check(lambda *a, **k: (_ for _ in ()).throw(OSError("down")), "0.1.0", {}, "a/b")


def test_check_finds_the_installer_past_a_newer_firmware_release():
    firmware = release(tag="v9.5.0", asset="bureau.bin")
    assert selfupdate.check(fetcher(firmware, release()), "0.1.0", {}, "a/b").version == "9.0.0"
    assert selfupdate.check(fetcher(release(), firmware), "0.1.0", {}, "a/b").version == "9.0.0"
    assert selfupdate.check(fetcher(firmware), "0.1.0", {}, "a/b") is None
    assert selfupdate.check(fetcher(release(tag="v9.9.0", draft=True), release()), "0.1.0", {}, "a/b").version == "9.0.0"


def test_sha_from_the_release_body():
    body = f"{SHA}  Bureau-Setup-9.0.0.exe\n"
    offer = selfupdate.check(fetcher(release(digest=False, body=body)), "0.1.0", {}, "a/b")
    assert offer.sha256 == SHA
    assert selfupdate.check(fetcher(release(digest=False)), "0.1.0", {}, "a/b").sha256 is None


def test_settings_are_the_validated_config_values(tmp_path, monkeypatch):
    from bureau import config
    p = tmp_path / "config.toml"
    p.write_text('[updates]\nrepo = "org/Bureau"\ninterval_h = 12\ncompanion = true\n')
    monkeypatch.setattr(config, "config_dir", lambda: tmp_path)
    s = selfupdate.settings(config.load(p).updates)
    assert (s.repo, s.interval_h, s.companion) == ("org/Bureau", 12, True)
    p.write_text('[updates]\ninterval_h = 9999\n')
    assert config.load(p).updates.interval_h == 168                     # one clamp, in config.py
    assert selfupdate.settings(config.load(p).updates).interval_h == 168


def test_settings_default_when_the_config_is_broken(monkeypatch):
    from bureau import config
    monkeypatch.setattr(config, "load", lambda *a: (_ for _ in ()).throw(config.ConfigError("bad")))
    s = selfupdate.settings()
    assert s.repo == config.RELEASES_REPO and s.interval_h == 6.0


def test_skip_state_roundtrip(tmp_path):
    p = tmp_path / "u.json"
    selfupdate.skip_version("9.0.0", p)
    assert selfupdate.load_state(p)["skipped"] == "9.0.0"


class Recorder:
    def __init__(self, payload=PAYLOAD):
        self.downloads, self.launched, self.payload = [], [], payload

    def download(self, offer):
        self.downloads.append(offer.url)
        return self.payload

    def popen(self, argv, **kw):
        self.launched.append((argv, kw))


@pytest.fixture
def frozen_windows(monkeypatch):
    monkeypatch.setattr(selfupdate.sys, "platform", "win32")
    monkeypatch.setattr(selfupdate.sys, "frozen", True, raising=False)
    monkeypatch.setattr(selfupdate, "EXPECTED_PUBLISHER", "CN=Bureau Test")


def offer(sha=SHA):
    return selfupdate.Offer("v9.0.0", "9.0.0", "Bureau-Setup-9.0.0.exe", "https://github.com/x/y/a.exe", sha256=sha)


def test_install_verifies_then_launches_an_argv_list(frozen_windows, tmp_path):
    r = Recorder()
    dest = selfupdate.install(offer(), r.download, r.popen, tmp_path, verify=lambda p: None)
    argv, kw = r.launched[0]
    assert argv[0] == str(dest) and "/CLOSEAPPLICATIONS" in argv and isinstance(argv, list)
    assert "shell" not in kw


def test_hash_mismatch_never_launches(frozen_windows, tmp_path):
    get = lambda url, headers=None, **kw: b"tampered"
    with pytest.raises(selfupdate.UpdateError, match="SHA-256"):
        selfupdate.install(offer(), lambda o: releases.download(o, "", 1000, get), lambda *a, **k: pytest.fail("launched"), tmp_path)



def test_non_installer_installs_do_not_self_update(tmp_path, monkeypatch):
    monkeypatch.setattr(selfupdate.sys, "frozen", False, raising=False)
    r = Recorder()
    with pytest.raises(selfupdate.UpdateError, match="git pull"):
        selfupdate.install(offer(), r.download, r.popen, tmp_path)
    assert r.downloads == [] and r.launched == []


def test_checking_downloads_and_launches_nothing(frozen_windows, monkeypatch):
    monkeypatch.setattr(selfupdate, "_download", lambda *a: pytest.fail("downloaded"))
    monkeypatch.setattr(selfupdate.subprocess, "Popen", lambda *a, **k: pytest.fail("launched"))
    out = []
    assert selfupdate.main(check_only=True, out=out.append, get=fetcher(release())) == 0
    assert any("9.0.0" in line for line in out)


def test_cli_no_means_no(frozen_windows, monkeypatch):
    monkeypatch.setattr(selfupdate, "install", lambda *a, **k: pytest.fail("installed"))
    assert selfupdate.main(ask=lambda q: False, out=lambda s: None, get=fetcher(release())) == 0


def test_tray_update_asks_first(frozen_windows, actions, monkeypatch):
    installed = []
    monkeypatch.setattr(selfupdate, "install", lambda o, **k: installed.append(o))
    actions.offer = offer()
    # No: nothing installed, the app keeps running.
    answers = iter([False, False])
    actions.ask = lambda q: next(answers)
    assert actions.update() is False and installed == [] and actions.quits == []
    # Yes: installer started, then the tray quits so its files can be replaced.
    actions.ask = lambda q: True
    assert actions.update() is True and len(installed) == 1 and actions.quits == [1]


def test_tray_update_skip_remembers(frozen_windows, actions, monkeypatch):
    actions.offer = offer()
    actions.ask = lambda q: "Skip" in q
    assert actions.update() is False
    assert selfupdate.load_state()["skipped"] == "9.0.0" and actions.offer is None


def test_tray_update_on_a_checkout_only_explains(actions, monkeypatch):
    monkeypatch.setattr(selfupdate.sys, "frozen", False, raising=False)
    msgs = []
    actions.message = msgs.append
    actions.ask = lambda q: pytest.fail("asked")
    actions.offer = offer()
    assert actions.update() is False and "git pull" in msgs[0]


def test_unpinned_windows_build_stays_check_only_in_cli_and_tray(actions, monkeypatch):
    monkeypatch.setattr(selfupdate.sys, "platform", "win32")
    monkeypatch.setattr(selfupdate.sys, "frozen", True, raising=False)
    monkeypatch.setattr(selfupdate, "EXPECTED_PUBLISHER", "")
    monkeypatch.delenv("BUREAU_UPDATE_PUBLISHER", raising=False)
    monkeypatch.delenv("BUREAU_ALLOW_UNSIGNED_UPDATE", raising=False)
    monkeypatch.setattr(selfupdate, "install", lambda *a, **k: pytest.fail("installed"))
    out = []
    assert selfupdate.main(ask=lambda q: pytest.fail("asked"), out=out.append, get=fetcher(release())) == 0
    assert any("pinned publisher" in line for line in out)
    msgs = []
    actions.message = msgs.append
    actions.ask = lambda q: pytest.fail("asked")
    actions.offer = offer()
    assert actions.update() is False and "pinned publisher" in msgs[0]


def test_backoff_grows_and_is_capped():
    assert selfupdate.next_delay_s(6, 0) < selfupdate.next_delay_s(6, 2)
    assert selfupdate.next_delay_s(6, 10) <= 24 * 3600 * 1.1


def test_an_unexpected_error_does_not_end_the_update_checks(monkeypatch):
    import threading
    from types import SimpleNamespace
    app = object.__new__(tray._TrayApp)
    app.actions, app.icon = SimpleNamespace(offer=None), None
    calls = []

    def check(repo=None):
        calls.append(repo)
        if len(calls) == 1:
            raise RuntimeError("odd")   # e.g. something urllib didn't wrap
        app._stop_updates.set()
        return None
    monkeypatch.setattr(selfupdate, "settings", lambda: SimpleNamespace(companion=True, repo="o/r", interval_h=6))
    monkeypatch.setattr(selfupdate, "check", check)
    failures = []
    monkeypatch.setattr(selfupdate, "next_delay_s", lambda h, f: failures.append(f) or 0)
    t = threading.Thread(target=app._check_updates)
    t.start()
    t.join(5)
    assert not t.is_alive() and len(calls) == 2 and failures[0] == 1


def test_tray_update_check_honours_initial_delay_and_cancels(monkeypatch):
    from bureau.config import UpdatesConfig

    checks = []
    monkeypatch.setattr(selfupdate, "settings", lambda: UpdatesConfig(companion=True, interval_h=6.0))
    monkeypatch.setattr(selfupdate, "check", lambda **kw: checks.append(kw) or None)
    app = tray._TrayApp(None, lambda: None, initial_update_delay=30.0)
    waits = []

    def fake_wait(timeout=None):
        waits.append(timeout)
        app._stop_updates.set()
        return True

    monkeypatch.setattr(app._stop_updates, "wait", fake_wait)
    app._check_updates()
    assert waits == [30.0] and checks == []


def test_tray_win32_shutdown_handlers():
    stopped = []

    class FakeIcon:
        _message_handlers = {}
        _hwnd = None

        def stop(self):
            stopped.append(1)

    icon = FakeIcon()
    tray._install_win32_shutdown(icon)
    assert icon._message_handlers[tray.WM_QUERYENDSESSION](0, 0) == 1
    assert icon._message_handlers[tray.WM_ENDSESSION](0, 0) == 0 and stopped == []
    assert icon._message_handlers[tray.WM_ENDSESSION](1, 0) == 0 and stopped == [1]
    assert icon._message_handlers[tray.WM_CLOSE](0, 0) == 0 and stopped == [1, 1]


def test_release_packaging_avoids_common_av_false_positive_triggers():
    release_dir = Path(__file__).resolve().parent.parent / "release"
    spec = (release_dir / "bureau.spec").read_text(encoding="utf-8")
    build = (release_dir / "build.ps1").read_text(encoding="utf-8")
    iss = (release_dir / "bureau.iss").read_text(encoding="utf-8")

    assert "noarchive=True" in spec
    assert '"pynput"' in spec and "excludes=" in spec
    assert "version=version_info(" in spec
    assert "upx=False" in spec
    assert 'collect_submodules("keyring.backends")' not in spec

    assert '"--extra", "keys"' not in build

    assert "taskkill" not in iss.lower()
    assert "runhidden" not in iss.lower()
    assert "SolidCompression=no" in iss
    assert tray.TRAY_WINDOW_TITLE in iss
