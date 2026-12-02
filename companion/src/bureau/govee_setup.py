"""`bureau govee-scan [--ble] [--add]`: find Govee lights and add them to config.toml.

LAN lights are written with their device id, not their address, so the companion
keeps finding them when the router hands out a new address. Bluetooth lights are
written with their Bluetooth address and model. Entries are only ever appended;
nothing already in the file is changed.
"""

from __future__ import annotations

import json
import re
import tomllib
from pathlib import Path
from typing import Any, Callable

from .protocol import printable
from .providers.common.lights import MAX_LIGHTS, normalize_device

NO_LIGHTS = ("no lights answered. In the Govee Home app, open each light's settings and turn on "
             "LAN Control (not every model has it). If the companion is running, stop it and try "
             "again: the lights answer on a port it also listens on. Lights without LAN Control: "
             "try `bureau govee-scan --ble`.")
NO_BLE_LIGHTS = ("no Govee lights heard over Bluetooth. Is Bluetooth on, and the light powered and "
                 "within a few metres?")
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


def print_found(found: list[dict[str, Any]], out: Callable[[str], None] = print) -> None:
    for light in found:
        model = printable(light["model"], 32)
        if "address" in light:
            address, name = printable(light["address"], 64), printable(light["name"], 120)
            out(f"{address}  model {model:<8} signal {printable(light['rssi'], 12)} dBm  ({name})")
        else:
            ip, device = printable(light["ip"], 64), printable(light["device"], 64)
            out(f"{ip:<16} model {model:<8} device {device}")
    if not found:
        out(NO_LIGHTS)


def add_lights(found: list[dict[str, Any]], path: Path,
               ask: Callable[[str], str] = input, out: Callable[[str], None] = print) -> int:
    """Ask for a name for each new light and append it to config.toml. -> how many were added.
    `found` holds LAN lights ({"ip", "device", "model"}) or Bluetooth ones ({"address", "model"})."""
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
    by_address = {normalize_device(str(x["address"])): str(x.get("id", "?"))
                  for x in existing if x.get("kind") == "govee-ble" and x.get("address")}
    count = len(existing)

    blocks: list[str] = []
    for light in found:
        ble = "address" in light
        model = printable(light["model"], 32)
        label = (f"{model} {printable(light['address'], 64)}" if ble
                 else f"{model} at {printable(light['ip'], 64)}")
        if ble:
            address = normalize_device(light["address"])
            if address in by_address:
                out(f"{label} is already set up as {by_address[address]!r}")
                continue
            # A LAN light's device id is two bytes and then its Bluetooth address.
            lan = next((lid for dev, lid in by_device.items() if dev.endswith(address)), None)
            if lan:
                out(f"{label} is already set up as {lan!r} over the LAN (better: no Bluetooth needed)")
                continue
        elif light["device"] in by_device:
            out(f"{label} is already set up as {by_device[light['device']]!r}")
            continue
        elif light["ip"] in by_ip:
            out(f"{label} is set up as {by_ip[light['ip']]!r} by address. Add\n"
                f"    device = {toml_str(printable(light['device'], 64))}\n"
                f"  to it in {path.name} so it keeps working if the address changes.")
            continue
        if count >= MAX_LIGHTS:
            out(f"the board shows up to {MAX_LIGHTS} lights; {label} was left out")
            continue
        try:
            name = ask(f"Name for {label} (Enter to skip): ").strip()
        except EOFError:
            break
        if not name:
            continue
        if len(name.encode()) > NAME_BYTES:
            name = name.encode()[:NAME_BYTES].decode("utf-8", "ignore").rstrip()
            out(f"  shortened to {printable(name, NAME_BYTES)!r} to fit on the board")
        light_id = make_id(name, taken)
        taken.add(light_id)
        count += 1
        head = f'[[lights]]\nid = {toml_str(light_id)}\nname = {toml_str(name)}\n'
        if ble:
            blocks.append(head + f'kind = "govee-ble"\naddress = {toml_str(address)}\n'
                                 f'sku = {toml_str(light["model"])}\n')
        else:
            blocks.append(head + f'kind = "govee"\ndevice = {toml_str(light["device"])}\n')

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
