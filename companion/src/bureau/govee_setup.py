"""`bureau govee-scan [--add]`: find Govee lights and add them to config.toml.

Lights are written with their device id, not their address, so the companion
keeps finding them when the router hands out a new address. Entries are only
ever appended; nothing already in the file is changed.
"""

from __future__ import annotations

import json
import re
import tomllib
from pathlib import Path
from typing import Callable

from .providers.common.lights import MAX_LIGHTS, normalize_device

NO_LIGHTS = ("no lights answered. In the Govee Home app, open each light's settings and turn on "
             "LAN Control (not every model has it). If the companion is running, stop it and try "
             "again: the lights answer on a port it also listens on.")
NAME_BYTES = 31   # the board keeps names up to 31 bytes of UTF-8


def toml_str(value: str) -> str:
    # A JSON string is a valid TOML basic string (same escapes, \uXXXX included).
    return json.dumps(value, ensure_ascii=False)


def make_id(name: str, taken: set[str]) -> str:
    base = re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")[:24] or "light"
    light_id, n = base, 2
    while light_id in taken:
        light_id, n = f"{base}-{n}", n + 1
    return light_id


def print_found(found: list[dict[str, str]], out: Callable[[str], None] = print) -> None:
    for light in found:
        out(f"{light['ip']:<16} model {light['model']:<8} device {light['device']}")
    if not found:
        out(NO_LIGHTS)


def add_lights(found: list[dict[str, str]], path: Path,
               ask: Callable[[str], str] = input, out: Callable[[str], None] = print) -> int:
    """Ask for a name for each new light and append it to config.toml. -> how many were added."""
    if not found:
        out(NO_LIGHTS)
        return 0
    text = path.read_text(encoding="utf-8") if path.exists() else ""
    try:
        existing = tomllib.loads(text).get("lights", [])
    except tomllib.TOMLDecodeError as e:
        out(f"{path} isn't valid TOML ({e}); fix it first, nothing was changed")
        return 0
    existing = [x for x in existing if isinstance(x, dict)]
    taken = {str(x.get("id", "")) for x in existing}
    by_device = {normalize_device(str(x["device"])): str(x.get("id", "?"))
                 for x in existing if x.get("kind") == "govee" and x.get("device")}
    by_ip = {str(x["ip"]): str(x.get("id", "?"))
             for x in existing if x.get("kind") == "govee" and x.get("ip") and not x.get("device")}
    count = len(existing)

    blocks: list[str] = []
    for light in found:
        if light["device"] in by_device:
            out(f"{light['model']} at {light['ip']} is already set up as {by_device[light['device']]!r}")
            continue
        if light["ip"] in by_ip:
            out(f"{light['model']} at {light['ip']} is set up as {by_ip[light['ip']]!r} by address. Add\n"
                f"    device = {toml_str(light['device'])}\n"
                f"  to it in {path.name} so it keeps working if the address changes.")
            continue
        if count >= MAX_LIGHTS:
            out(f"the board shows up to {MAX_LIGHTS} lights; {light['model']} at {light['ip']} was left out")
            continue
        try:
            name = ask(f"Name for {light['model']} at {light['ip']} (Enter to skip): ").strip()
        except EOFError:
            break
        if not name:
            continue
        if len(name.encode()) > NAME_BYTES:
            name = name.encode()[:NAME_BYTES].decode("utf-8", "ignore").rstrip()
            out(f"  shortened to {name!r} to fit on the board")
        light_id = make_id(name, taken)
        taken.add(light_id)
        count += 1
        blocks.append(f'[[lights]]\nid = {toml_str(light_id)}\nname = {toml_str(name)}\n'
                      f'kind = "govee"\ndevice = {toml_str(light["device"])}\n')

    if not blocks:
        out("nothing added")
        return 0
    sep = "" if not text or text.endswith("\n\n") else ("\n" if text.endswith("\n") else "\n\n")
    new_text = text + sep + "\n".join(blocks)
    try:
        tomllib.loads(new_text)   # never leave a file the companion can't read
    except tomllib.TOMLDecodeError as e:
        out(f"couldn't write a valid {path.name} ({e}); nothing was changed")
        return 0
    if not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.touch(mode=0o600)   # like `bureau init`: the file can hold secret calendar addresses
    path.write_text(new_text, encoding="utf-8")
    out(f"added {len(blocks)} light{'s' if len(blocks) > 1 else ''} to {path}. "
        "Restart the companion to see them on the board.")
    return len(blocks)
