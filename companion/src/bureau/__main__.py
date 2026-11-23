"""bureau [run] | init | set-token | set-stm-key | doctor"""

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
