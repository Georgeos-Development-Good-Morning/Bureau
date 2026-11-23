"""Claude Code: hooks, status line, the board payload and `claude-setup`."""

import asyncio
import json

import pytest

from bureau import config
from bureau.__main__ import main
from bureau.app import Companion
from bureau.providers import load as load_providers
from bureau.providers.common import claude_code
from bureau.providers.common.claude_code import ClaudeCode, ClaudeConfig

NOW = 1_800_000_000.0


def hook(name, sid="s1", cwd="/home/me/bureau", **extra):
    return {"hook_event_name": name, "session_id": sid, "cwd": cwd, **extra}


def test_waiting_comes_and_goes():
    c = ClaudeCode(ClaudeConfig(enabled=True))
    c.on_hook(hook("Notification", notification_type="permission_prompt"), now=NOW)
    c.on_hook(hook("Notification", sid="s2", cwd="/w/site", notification_type="idle_prompt"), now=NOW + 60)
    c.on_hook(hook("Notification", sid="s3", notification_type="auth_success"), now=NOW)  # not a wait
    assert c.payload(now=NOW + 180)["waiting"] == [
        {"project": "bureau", "reason": "permission", "since_min": 3},
        {"project": "site", "reason": "input", "since_min": 2},
    ]
    # Asked again while still waiting: keeps the first time.
    c.on_hook(hook("Notification", notification_type="idle_prompt"), now=NOW + 120)
    assert c.payload(now=NOW + 180)["waiting"][0] == {"project": "bureau", "reason": "input", "since_min": 3}
    c.on_hook(hook("PostToolUse"), now=NOW + 200)
    c.on_hook(hook("UserPromptSubmit", sid="s2"), now=NOW + 200)
    assert c.payload(now=NOW + 200)["waiting"] == []


def test_waiting_is_forgotten_after_half_a_day():
    c = ClaudeCode(ClaudeConfig(enabled=True))
    c.on_hook(hook("Notification", notification_type="elicitation_dialog"), now=NOW)
    assert c.payload(now=NOW + 3600)["waiting"][0]["reason"] == "question"
    assert c.payload(now=NOW + 13 * 3600)["waiting"] == []


def test_status_line_usage_and_text():
    c = ClaudeCode(ClaudeConfig(enabled=True))
    assert c.payload(now=NOW) == {"waiting": []}  # nothing known yet: no numbers
    status = {
        "model": {"id": "x", "display_name": "Opus"},
        "workspace": {"current_dir": "/home/me/bureau"},
        "rate_limits": {
            "five_hour": {"used_percentage": 41.6, "resets_at": NOW + 2 * 3600 + 13 * 60},
            "seven_day": {"used_percentage": 18, "resets_at": NOW + 3 * 86400},
        },
    }
    c.session = c.week = None
    text = c.on_status(status)
    assert text.startswith("Opus · bureau · session ")
    p = c.payload(now=NOW)
    assert p["session"] == {"pct": 42, "resets_in_min": 133}
    assert p["week"] == {"pct": 18, "resets_in_min": 3 * 1440}
    # Once a window has reset, its old number no longer applies.
    assert c.payload(now=NOW + 3 * 3600)["session"] == {"pct": 0}
    # A status without rate limits (an API key, or an older Claude Code) keeps what was known.
    c.on_status({"model": {"display_name": "Opus"}})
    assert c.payload(now=NOW)["session"]["pct"] == 42


def test_bad_input_is_ignored():
    c = ClaudeCode(ClaudeConfig(enabled=True))
    c.on_hook({})
    c.on_hook(hook("Notification"))
    c.on_status({"rate_limits": {"five_hour": {"used_percentage": "lots"}, "seven_day": None}})
    c.on_status({"rate_limits": "nope"})
    assert c.payload() == {"waiting": []}


def test_capability_only_when_turned_on():
    assert ClaudeCode(ClaudeConfig()).capabilities == set()
    assert ClaudeCode(ClaudeConfig(enabled=True)).capabilities == {"claude"}


async def post(port, path, body, header=True):
    reader, writer = await asyncio.open_connection("127.0.0.1", port)
    data = json.dumps(body).encode()
    extra = "X-Bureau: 1\r\n" if header else ""
    writer.write(f"POST {path} HTTP/1.1\r\nHost: x\r\n{extra}Content-Length: {len(data)}\r\n\r\n".encode()
                 + data)
    await writer.drain()
    raw = await reader.read()
    writer.close()
    head, _, body = raw.partition(b"\r\n\r\n")
    return int(head.split()[1]), body.decode()


async def test_web_server(unused_tcp_port):
    c = ClaudeCode(ClaudeConfig(enabled=True, port=unused_tcp_port))
    await c.start()
    try:
        assert (await post(unused_tcp_port, "/hook", hook("Notification", notification_type="permission_prompt"),
                           header=False))[0] == 403   # a web page can't post here
        assert c.payload()["waiting"] == []
        assert await post(unused_tcp_port, "/hook",
                          hook("Notification", notification_type="permission_prompt")) == (200, "")
        assert c.payload()["waiting"][0]["reason"] == "permission"
        code, text = await post(unused_tcp_port, "/status", {"model": {"display_name": "Sonnet"},
                                "rate_limits": {"five_hour": {"used_percentage": 7}}})
        assert code == 200 and text == "Sonnet · session 7%"
        assert (await post(unused_tcp_port, "/nope", {}))[0] == 404
    finally:
        await c.stop()


@pytest.fixture
def unused_tcp_port():
    import socket

    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def test_install_and_remove_keep_other_settings():
    mine = {"type": "command", "command": "notify-send hi"}
    settings = {"model": "opus", "hooks": {"Stop": [{"hooks": [mine]}]}}
    settings, added = claude_code.install(settings, 8766)
    assert added and "127.0.0.1:8766/status" in settings["statusLine"]["command"]
    assert claude_code.is_installed(settings, 8766)
    assert settings["hooks"]["Stop"][0] == {"hooks": [mine]}
    assert set(settings["hooks"]) == set(claude_code.HOOK_EVENTS)
    again, _ = claude_code.install(json.loads(json.dumps(settings)), 8766)
    assert again == settings                                   # nothing added twice
    removed = claude_code.remove(settings, 8766)
    assert removed == {"model": "opus", "hooks": {"Stop": [{"hooks": [mine]}]}}


def test_install_keeps_an_existing_status_line():
    settings, added = claude_code.install({"statusLine": {"type": "command", "command": "my-line"}})
    assert not added and settings["statusLine"]["command"] == "my-line"


def test_claude_setup_command(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("CLAUDE_CONFIG_DIR", str(tmp_path / "claude"))
    monkeypatch.setenv("BUREAU_CONFIG_DIR", str(tmp_path / "bureau"))
    monkeypatch.setenv("BUREAU_TOKEN", "t")
    main(["claude-setup"])
    settings = json.loads((tmp_path / "claude" / "settings.json").read_text())
    assert claude_code.is_installed(settings)
    cfg = config.load()
    assert cfg.claude.enabled and cfg.claude.port == 8766
    assert "claude" in Companion(cfg, load_providers("linux")).capabilities
    main(["claude-setup"])            # twice is fine
    assert (tmp_path / "bureau" / "config.toml").read_text().count("\n[claude]") == 1
    main(["claude-setup", "--remove"])
    assert json.loads((tmp_path / "claude" / "settings.json").read_text()) == {}
