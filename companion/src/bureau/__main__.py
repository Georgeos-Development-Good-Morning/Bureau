"""bureau [run] | init | set-token | set-stm-key | set-github-token | govee-scan | update | doctor
| claude-hook | claude-statusline | claude-setup"""

from __future__ import annotations

import sys

# Imports are inside the functions: Claude Code runs `claude-hook` and
# `claude-statusline` on every prompt and tool call, so those must not pay for
# asyncio, websockets, psutil or keyring.


def main(argv: list[str] | None = None) -> None:
    args_in = sys.argv[1:] if argv is None else argv
    if args_in[:1] == ["claude-hook"]:
        from .claude_hook import hook_main

        raise SystemExit(hook_main())
    if args_in[:1] == ["claude-statusline"]:
        from .claude_hook import statusline_main

        raise SystemExit(statusline_main(args_in[1:]))
    _main(args_in)


def _main(argv: list[str]) -> None:
    import argparse
    import asyncio
    import getpass
    import logging

    from . import config, providers, redact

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
    up = sub.add_parser("update", help="send new firmware to the board over Wi-Fi")
    up.add_argument("file", help="the firmware file (bureau.bin)")
    sub.add_parser("doctor", help="show what this machine supports")
    sub.add_parser("claude-hook", help="(run by Claude Code's hooks) record a session event")
    sl = sub.add_parser("claude-statusline", help="(run by Claude Code's status line) record usage, print a line")
    sl.add_argument("--then", help="your own status-line command, whose output is shown instead")
    cs = sub.add_parser("claude-setup", help="add Bureau's hooks to Claude Code's settings.json")
    cs.add_argument("--write", action="store_true", help="change settings.json (a backup is made)")
    cs.add_argument("--remove", action="store_true", help="take Bureau's hooks out again")
    cs.add_argument("--settings", help="settings.json to edit (default: ~/.claude/settings.json)")
    args = ap.parse_args(argv)

    logging.basicConfig(
        level=logging.DEBUG if args.verbose else logging.INFO,
        format="%(asctime)s %(levelname)-7s %(name)s: %(message)s",
        datefmt="%H:%M:%S",
    )
    # websockets' debug log prints the start of every frame, which for `hello`
    # is the board token. Keep it at INFO even with -v.
    logging.getLogger("websockets").setLevel(logging.INFO)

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
    if args.cmd == "update":
        from .ota import send_update

        cfg = config.load()
        raise SystemExit(0 if send_update(args.host or cfg.host, args.port or cfg.port, cfg.token, args.file) else 1)
    if args.cmd == "doctor":
        doctor()
        return
    if args.cmd == "claude-hook":
        from .claude_hook import hook_main

        raise SystemExit(hook_main())
    if args.cmd == "claude-statusline":
        from .claude_hook import statusline_main

        raise SystemExit(statusline_main(["--then", args.then] if args.then else []))
    if args.cmd == "claude-setup":
        from pathlib import Path

        from .claude_setup import main as setup

        raise SystemExit(setup(write=args.write, undo=args.remove,
                               path=Path(args.settings).expanduser() if args.settings else None))

    cfg = config.load()
    redact.install(config.secrets(cfg))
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


def doctor() -> None:
    """What this machine supports, with a sample of each payload. Never prints a secret."""
    import json

    from . import __version__, config, providers, redact
    from .app import Companion

    p = providers.load()
    cfg = config.load()
    redact.install(config.secrets(cfg))
    companion = Companion(cfg, p)
    print(f"bureau {__version__} on {p.os_name}")
    print(f"config dir: {config.config_dir()}")
    print("secrets:")
    for name, (value, source) in config.secret_sources(cfg).items():
        print(f"  {name:<14} {redact.describe_secret(value)}{f', from {source}' if value else ''}")
    for n, url in enumerate(cfg.countdowns.urls, 1):
        print(f"  calendar feed {n}: {redact.redact_url(url)}")
    print(f"capabilities: {', '.join(sorted(companion.capabilities)) or '(none)'}")

    def show(label: str, read) -> None:
        try:
            out = read()
        except Exception as e:     # one broken integration shouldn't hide the rest
            print(f"{label}: failed ({type(e).__name__}: {e})")
            return
        print(f"{label}:", json.dumps(out, indent=2, ensure_ascii=False))

    show("sample stats", companion.stats_payload)
    caps = companion.capabilities
    for cap, read in (("transit", companion.transit.read), ("github", companion.github.read),
                      ("countdowns", companion.countdowns.read), ("uptime", companion.uptime.read),
                      ("lights", companion.lights.payload)):
        if cap in caps:
            show(cap, read)
    claude_doctor(companion)


def claude_doctor(companion) -> None:
    from . import claude_setup

    tracker = companion.claude
    print(f"claude: {'enabled' if tracker.config.enabled else 'off (set [claude] enabled = true)'}")
    try:
        info = tracker.doctor()
        hooks = claude_setup.status()
    except Exception as e:
        print(f"  failed ({type(e).__name__}: {e})")
        return
    for key, value in info.items():
        print(f"  {key}: {value}")
    missing = [e for e in claude_setup.EVENTS if e not in hooks["hooks"]]
    print(f"  Claude Code settings.json: {hooks['settings']}")
    print(f"  hooks installed: {', '.join(hooks['hooks']) or 'none'}"
          + (f" (missing: {', '.join(missing)}; run `bureau claude-setup`)" if missing else ""))
    print(f"  status line: {hooks['statusline']}")


if __name__ == "__main__":
    main()
