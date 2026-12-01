"""bureau [run] | tray | self-update | init | pair | autostart | set-token | set-stm-key | set-transit-key | transit-find | set-github-token | set-govee-key | govee-scan
| update | check-update | doctor | board-info | screenshot | perf
| claude-hook | claude-statusline | claude-setup | omp-setup"""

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
    from .config import ConfigError

    try:
        _main(args_in)
    except ConfigError as e:
        raise SystemExit(f"bureau: {e}") from None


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
    sub.add_parser("tray", help="run the companion with a tray icon (needs the tray extra)")
    su = sub.add_parser("self-update", help="check GitHub Releases for a newer installer (asks before installing)")
    su.add_argument("--check", action="store_true", help="only say whether one is available")
    sub.add_parser("init", help="create an example config.toml")
    pr = sub.add_parser("pair", help="pair this computer with the board (type the code it shows)")
    pr.add_argument("--name", help="what the board calls this computer (default: its host name)")
    au = sub.add_parser("autostart", help="start the companion when you log in (per user, no admin)")
    au_mode = au.add_mutually_exclusive_group()
    au_mode.add_argument("--enable", action="store_true", help="install the login item")
    au_mode.add_argument("--disable", action="store_true", help="remove it")
    au_mode.add_argument("--status", action="store_true", help="say whether it is on (the default)")
    au_tray = au.add_mutually_exclusive_group()
    au_tray.add_argument("--tray", dest="tray", action="store_true", default=None,
                         help="start the tray icon instead of the plain companion (default on Windows with the tray extra)")
    au_tray.add_argument("--no-tray", dest="tray", action="store_false", help="start the plain companion")
    sub.add_parser("set-token", help="store a board token by hand in the OS keychain (pairing is easier)")
    sub.add_parser("set-stm-key", help="store the STM (Montréal transit) API key in the OS keychain")
    sub.add_parser("set-transit-key", help="store a Transit app (transitapp.com) API key in the OS keychain")
    tf = sub.add_parser("transit-find", help="list Transit stops near a place, with their ids (uses 2 API calls)")
    tf.add_argument("where", help="latitude,longitude, e.g. 45.5017,-73.5673")
    tf.add_argument("--radius", type=int, default=400, help="metres around the place (at most 1500)")
    sub.add_parser("set-github-token", help="store a GitHub personal access token in the OS keychain")
    sub.add_parser("set-govee-key", help="store a Govee API key in the OS keychain (for light scenes)")
    gs = sub.add_parser("govee-scan", help="find Govee lights on this network (needs LAN Control on)")
    gs.add_argument("--add", action="store_true", help="name the lights found and add them to config.toml")
    gs.add_argument("--ble", action="store_true",
                    help="look over Bluetooth instead, for lights without LAN Control (needs the bluetooth extra)")
    up = sub.add_parser("update", help="send new firmware to the board over Wi-Fi")
    up.add_argument("file", help="the firmware file (bureau.bin)")
    up.add_argument("--force", action="store_true", help="install even if the image is older than the board's firmware")
    cu = sub.add_parser("check-update", help="look for newer firmware on GitHub Releases (installs nothing)")
    cu.add_argument("--board-version", help="the board's firmware version (default: its last report to the companion)")
    sub.add_parser("doctor", help="show what this machine supports")
    sub.add_parser("board-info", help="the board's memory, uptime and Wi-Fi, from its last report")
    ss = sub.add_parser("screenshot", help="save what the board's screen shows (needs Debug pages on, in its Settings)")
    ss.add_argument("out", nargs="?", help="where to save it (default bureau-screenshot-<time>.png)")
    pf = sub.add_parser("perf", help="the board's frame timing, touch, memory and stack numbers (needs Debug pages on)")
    pf.add_argument("--json", action="store_true", help="print the board's JSON as it is")
    sub.add_parser("claude-hook", help="(run by Claude Code's hooks) record a session event")
    sl = sub.add_parser("claude-statusline", help="(run by Claude Code's status line) record usage, print a line")
    sl.add_argument("--then", help="your own status-line command, whose output is shown instead")
    cs = sub.add_parser("claude-setup", help="add Bureau's hooks to Claude Code's settings.json")
    cs.add_argument("--write", action="store_true", help="change settings.json (a backup is made)")
    cs.add_argument("--remove", action="store_true", help="take Bureau's hooks out again")
    cs.add_argument("--settings", help="settings.json to edit (default: ~/.claude/settings.json)")
    om = sub.add_parser("omp-setup", help="show omp agent sessions on the board's Claude Code page")
    om.add_argument("--write", action="store_true", help="write the omp extension")
    om.add_argument("--remove", action="store_true", help="delete it again")
    # --host/--port also work after the command (`bureau pair --host x`); SUPPRESS keeps a
    # value given before the command when the subcommand doesn't repeat it.
    for sp in sub.choices.values():
        sp.add_argument("--host", default=argparse.SUPPRESS, help="override board host")
        sp.add_argument("--port", type=int, default=argparse.SUPPRESS, help="override board port")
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
    if args.cmd == "pair":
        from .pairing import run as pair

        cfg = config.load()
        raise SystemExit(pair(args.host, args.port, cfg.host, cfg.port, args.name, cfg_tls_port=cfg.tls_port))
    if args.cmd == "autostart":
        from .autostart import main as autostart

        raise SystemExit(autostart(enable=args.enable, disable=args.disable, tray=args.tray))
    if args.cmd == "tray":
        from .tray import main as tray_main

        raise SystemExit(tray_main(args.host, args.port, args.verbose))
    if args.cmd == "self-update":
        from .selfupdate import main as self_update

        raise SystemExit(self_update(check_only=args.check))
    if args.cmd == "set-token":
        config.set_token(getpass.getpass("Board token: ").strip())
        print("saved to the OS keychain")
        return
    if args.cmd == "set-stm-key":
        config.set_stm_key(getpass.getpass("STM API key: ").strip())
        print("saved to the OS keychain")
        return
    if args.cmd == "set-transit-key":
        config.set_transit_app_key(getpass.getpass("Transit API key: ").strip())
        print("saved to the OS keychain")
        return
    if args.cmd == "transit-find":
        raise SystemExit(transit_find(args.where, args.radius))
    if args.cmd == "set-github-token":
        config.set_github_token(getpass.getpass("GitHub token: ").strip())
        print("saved to the OS keychain")
        return
    if args.cmd == "set-govee-key":
        config.set_govee_key(getpass.getpass("Govee API key: ").strip())
        print("saved to the OS keychain")
        return
    if args.cmd == "govee-scan":
        from .govee_setup import NO_BLE_LIGHTS, add_lights, print_found
        from .providers.common import govee_ble
        from .providers.common.lights import govee_scan

        again = "bureau govee-scan --ble --add" if args.ble else "bureau govee-scan --add"
        try:
            if args.ble:
                if not govee_ble.bluetooth_available():
                    raise SystemExit("Bluetooth needs the bluetooth extra: add --extra bluetooth to your usual "
                                     "`uv sync` (it removes extras it isn't given)")
                found = asyncio.run(govee_ble.discover())
                if not found:
                    raise SystemExit(NO_BLE_LIGHTS)
            else:
                found = govee_scan()
        except OSError as e:
            raise SystemExit(f"couldn't scan for lights: {e}")
        if args.add:
            add_lights(found, config.config_dir() / "config.toml")
        else:
            print_found(found)
            if found:
                print(f"run `{again}` to name them and add them to config.toml")
        return
    if args.cmd == "update":
        from .ota import send_update

        cfg = config.load()
        # With the board's certificate saved, --port is its HTTPS port (tls.py).
        port, tls_port = args.port or cfg.port, args.port or cfg.tls_port
        raise SystemExit(0 if send_update(args.host or cfg.host, port, cfg.token, args.file, force=args.force,
                                          cert=cfg.board_cert, tls_port=tls_port) else 1)
    if args.cmd in ("screenshot", "perf"):
        from . import debug

        cfg = config.load()
        host, port, tls_port = args.host or cfg.host, args.port or cfg.port, args.port or cfg.tls_port
        if args.cmd == "screenshot":
            ok = debug.screenshot(host, port, cfg.token, args.out, cert=cfg.board_cert, tls_port=tls_port)
        else:
            ok = debug.perf(host, port, cfg.token, as_json=args.json, cert=cfg.board_cert, tls_port=tls_port)
        raise SystemExit(0 if ok else 1)
    if args.cmd == "check-update":
        from .updates import check_update_main

        raise SystemExit(check_update_main(config.load(), args.board_version))
    if args.cmd == "doctor":
        doctor()
        return
    if args.cmd == "board-info":
        from .board_info import main as board_info

        raise SystemExit(board_info())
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

    if args.cmd == "omp-setup":
        from .omp_setup import main as omp_setup

        raise SystemExit(omp_setup(write=args.write, undo=args.remove))

    cfg = config.load()
    redact.install(config.secrets(cfg))
    if args.host:
        cfg.host = args.host
    if args.port:
        cfg.port = args.port
    if not cfg.token:
        logging.warning("no board token set; run `bureau pair` (or `bureau set-token`, or set BUREAU_TOKEN)")

    from .app import Companion
    from .single_instance import ALREADY_RUNNING, InstanceLock

    with InstanceLock() as lock:
        if not lock.acquire():
            raise SystemExit(f"bureau: {ALREADY_RUNNING}")
        try:
            asyncio.run(Companion(cfg, providers.load(), token_source=config.get_token).run())
        except KeyboardInterrupt:
            pass


def transit_find(where: str, radius: int) -> int:
    """`bureau transit-find LAT,LON`: nearby stops, their routes and the id to put in config.toml."""
    from . import config
    from .providers.common.transit_app import TransitApp, TransitAppConfig, find_stops

    try:
        lat, lon = (float(x) for x in where.split(","))
    except ValueError:
        print("give the place as latitude,longitude, e.g. 45.5017,-73.5673 (right-click it in a map app)")
        return 2
    key = config.get_transit_app_key()
    if not key:
        print("no Transit API key yet; run `bureau set-transit-key` first")
        return 1
    source = TransitApp(TransitAppConfig(api_key=key, state=config.config_dir() / "transit-app-state.json"))
    try:
        found = find_stops(source, lat, lon, radius)
    except Exception as e:
        print(f"the Transit API didn't answer: {e}")
        return 1
    if not found:
        print(f"no stops within {radius} m; try a bigger --radius")
        return 1
    for s in found:
        code = f" #{s['code']}" if s["code"] else ""
        print(f"{s['metres']:>5} m  {s['name']}{code}")
        print(f"         stop = \"{s['id']}\"   routes: {', '.join(s['routes']) or '(none in service now)'}")
    print(f"\n({source.calls_this_month} Transit API calls used this month)")
    return 0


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
    if cfg.board_cert:
        from . import tls

        print(f"board connection: encrypted ({cfg.url}), certificate {tls.fingerprint(cfg.board_cert)}")
    else:
        print(f"board connection: NOT encrypted ({cfg.url}): run `bureau pair` again once the board's "
              "firmware has HTTPS (Settings > Computer shows a fingerprint)")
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

    for feed in companion.active_feeds():      # the same list a session sends from
        if feed.sample_label:
            show(feed.sample_label, feed.sample)
    claude_doctor(companion)
    board_doctor()


def board_doctor() -> None:
    """The board's last health report, if the running companion saved one (`bureau board-info`)."""
    from . import board_info

    diag = board_info.read()
    if diag is None:
        print("board: no report yet (the companion saves one each minute while connected; "
              "see `bureau board-info`)")
        return
    print("board (last report; `bureau board-info` for details):")
    for line in board_info.describe(diag)[:3]:
        print(f"  {line}")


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
