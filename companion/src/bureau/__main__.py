"""bureau [run] | init | set-token | set-stm-key | set-github-token | govee-scan | update | doctor"""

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


if __name__ == "__main__":
    main()
