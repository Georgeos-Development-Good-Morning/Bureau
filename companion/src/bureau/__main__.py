"""bureau [run] | init | set-token | set-stm-key | set-github-token | govee-scan | claude-setup | update | doctor"""

from __future__ import annotations

import argparse
import asyncio
import getpass
import json
import logging

from . import __version__, config, providers


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(prog="bureau", description="Bureau desk display companion")
    ap.add_argument("-v", "--verbose", action="store_true")
    ap.add_argument("--host", help="override board host (e.g. 192.168.1.50 or localhost)")
    ap.add_argument("--port", type=int, help="override board port")
    sub = ap.add_subparsers(dest="cmd")
    sub.add_parser("run", help="connect to the board (default)")
    sub.add_parser("init", help="create an example config.toml")
    sub.add_parser("set-token", help="store the board token in the OS keychain")
    sub.add_parser("set-stm-key", help="store the STM (Montréal transit) API key in the OS keychain")
    sub.add_parser("set-github-token", help="store a GitHub personal access token in the OS keychain")
    sub.add_parser("govee-scan", help="find Govee lights on this network (needs LAN Control on)")
    cs = sub.add_parser("claude-setup", help="send Claude Code's usage and alerts to the board (hooks)")
    cs.add_argument("--remove", action="store_true", help="take Bureau's hooks out of Claude Code")
    up = sub.add_parser("update", help="send new firmware to the board over Wi-Fi")
    up.add_argument("file", help="the firmware file (bureau.bin)")
    sub.add_parser("doctor", help="show what this machine supports")
    args = ap.parse_args(argv)

    logging.basicConfig(
        level=logging.DEBUG if args.verbose else logging.INFO,
        format="%(asctime)s %(levelname)-7s %(name)s: %(message)s",
        datefmt="%H:%M:%S",
    )

    if args.cmd == "init":
        print(f"config: {config.write_example()}")
        return
    if args.cmd == "set-token":
        config.set_token(getpass.getpass("Board token: ").strip())
        print("saved to the OS keychain")
        return
    if args.cmd == "set-stm-key":
        config.set_stm_key(getpass.getpass("STM API key: ").strip())
        print("saved to the OS keychain")
        return
    if args.cmd == "set-github-token":
        config.set_github_token(getpass.getpass("GitHub token: ").strip())
        print("saved to the OS keychain")
        return
    if args.cmd == "govee-scan":
        from .providers.common.lights import govee_scan

        found = govee_scan()
        for light in found:
            print(f"{light['ip']:<16} model {light['model']:<8} device {light['device']}")
        if not found:
            print("no lights answered. In the Govee Home app, open the light's settings and "
                  "turn on LAN Control; not every model has it.")
        return
    if args.cmd == "claude-setup":
        claude_setup(args.remove)
        return
    if args.cmd == "update":
        from .ota import send_update

        cfg = config.load()
        raise SystemExit(0 if send_update(args.host or cfg.host, args.port or cfg.port, cfg.token, args.file) else 1)
    if args.cmd == "doctor":
        from .app import Companion

        p = providers.load()
        companion = Companion(config.load(), p)
        print(f"bureau {__version__} on {p.os_name}")
        print(f"config dir: {config.config_dir()}")
        print(f"capabilities: {', '.join(sorted(companion.capabilities)) or '(none)'}")
        print("sample stats:", json.dumps(companion.stats_payload(), indent=2))
        if "transit" in companion.capabilities:
            print("transit:", json.dumps(companion.transit.read(), indent=2, ensure_ascii=False))
        if "github" in companion.capabilities:
            print("github:", json.dumps(companion.github.read(), indent=2))
        if "countdowns" in companion.capabilities:
            print("countdowns:", json.dumps(companion.countdowns.read(), indent=2, ensure_ascii=False))
        if "uptime" in companion.capabilities:
            print("uptime:", json.dumps(companion.uptime.read(), indent=2, ensure_ascii=False))
        if "claude" in companion.capabilities:
            from .providers.common import claude_code

            path = claude_code.settings_path()
            try:
                ok = claude_code.is_installed(json.loads(path.read_text(encoding="utf-8")),
                                              companion.config.claude.port)
            except (OSError, ValueError):
                ok = False
            print(f"claude: hooks {'set up' if ok else 'missing (run `bureau claude-setup`)'} in {path}")
        if "lights" in companion.capabilities:
            print("lights:", json.dumps(companion.lights.payload(), indent=2, ensure_ascii=False))
        return

    cfg = config.load()
    if args.host:
        cfg.host = args.host
    if args.port:
        cfg.port = args.port
    if not cfg.token:
        logging.warning("no board token set; run `bureau set-token` (or set BUREAU_TOKEN)")

    from .app import Companion

    try:
        asyncio.run(Companion(cfg, providers.load()).run())
    except KeyboardInterrupt:
        pass


def claude_setup(remove: bool) -> None:
    """Adds (or removes) Bureau's hooks and status line in Claude Code's settings,
    and the [claude] section in config.toml."""
    import shutil

    from .providers.common import claude_code

    port = config.load().claude.port
    path = claude_code.settings_path()
    settings: dict = {}
    if path.exists():
        try:
            settings = json.loads(path.read_text(encoding="utf-8") or "{}")
        except ValueError as e:
            raise SystemExit(f"{path} isn't valid JSON ({e}); fix it and try again")
        if not isinstance(settings, dict):
            raise SystemExit(f"{path} should hold a JSON object")
        shutil.copyfile(path, path.with_name(path.name + ".bak"))

    if remove:
        settings = claude_code.remove(settings, port)
    else:
        settings, line_added = claude_code.install(settings, port)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(settings, indent=2) + "\n", encoding="utf-8")
    if remove:
        print(f"removed Bureau's hooks from {path}")
        print("the [claude] section of config.toml is still there: delete it to hide the tab")
        return

    print(f"Claude Code hooks added to {path} (old file kept as {path.name}.bak)")
    if not line_added:
        print("\nYou already have a status line, so it was left alone. The usage numbers come")
        print("from the status line: add this at the top of your status line script, and use")
        print("\"$input\" where it read standard input:\n")
        print("  input=$(cat)")
        print(f"  printf '%s' \"$input\" | {claude_code.status_command(port)} >/dev/null 2>&1 &\n")

    cfg_path = config.write_example()
    text = cfg_path.read_text(encoding="utf-8")
    if not any(line.strip() == "[claude]" for line in text.splitlines()):
        cfg_path.write_text(text.rstrip("\n") + f"\n\n[claude]\nport = {port}\n", encoding="utf-8")
        print(f"turned on the Claude tab in {cfg_path}")
    print("Restart the companion and any open Claude Code sessions.")


if __name__ == "__main__":
    main()
