"""bureau [run] | init | set-token | set-stm-key | set-github-token | govee-scan | update | doctor"""

from __future__ import annotations

import argparse
import asyncio
import getpass
import json
import logging

from . import __version__, config, providers, redact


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


if __name__ == "__main__":
    main()
