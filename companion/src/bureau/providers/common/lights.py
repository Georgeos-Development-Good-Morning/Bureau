"""Smart lights for the board's Lights tab.

Three kinds, all set up in config.toml:

- govee: Govee lights, controlled directly over the local network (Govee's
  "LAN Control", which has to be switched on for each light in the Govee Home
  app). No account or key, except for scenes (below). The light also reports whether it is on.
- govee-ble: Govee lights without LAN Control, over this computer's Bluetooth (govee_ble.py).
  Only while the light is in range of the computer; the light answers status questions too.
- apple: anything in Apple Home, by running a shortcut from the Shortcuts app.
  Apple gives outside programs no direct way into Home, so this works on a Mac
  only, and the companion can't ask whether a light is on: a switch (an `on`
  and an `off` shortcut) is always reported with an unknown state, so the board
  offers On and Off rather than guessing; a scene (one `shortcut`) is just a button.

Govee LAN protocol: JSON over UDP. Commands go to the light on port 4003; the
light answers a status request on port 4002. A "scan" sent to the multicast
group 239.255.255.250:4001 makes every light answer, also on port 4002, with
its address and its device id (which never changes).

A Govee light is set up by its `device` id (`bureau govee-scan --add` writes
these), so the companion finds its address itself and follows it when the
router hands out a new one. A light set up with only an `ip` keeps that address.

Colours and whites go over the LAN too (`colorwc`). Scenes don't exist in the LAN
protocol: they come from Govee's cloud API (govee_cloud.py), only for lights set up
by device id and only with a Govee API key in the keychain.
"""

from __future__ import annotations

import ipaddress
import json
import logging
import math
import socket
import threading
import time
from dataclasses import dataclass
from typing import Any, Callable

from ..base import ActionError
from . import govee_ble
from .govee_cloud import GoveeCloud, Scene, pick_scenes

log = logging.getLogger(__name__)

GOVEE_SCAN = ("239.255.255.250", 4001)
GOVEE_LISTEN_PORT = 4002
GOVEE_CONTROL_PORT = 4003
MAX_LIGHTS = 6           # cards on the board
POLL_S = 5.0             # how often lights are asked for their state
STALE_S = 20.0           # no answer for this long: state unknown
SCAN_S = 300.0           # how often to look for lights' addresses when all are answering
LOST_SCAN_S = 15.0       # ...and while one is missing or silent
SEARCH_S = 10.0          # after starting, a light that hasn't answered yet is "searching", then "unreachable"
ALERT_RGB = (255, 110, 0)  # alert(): orange by default (an agent session needs you)...
ALERT_HOLD_S = 5.0         # ...for this long, before the light goes back to its own colour
USAGE_RGB = (255, 0, 0)    # red: the Claude plan's current session is nearly used up
KELVIN_MIN, KELVIN_MAX = 2000, 9000   # the whites the board can ask for (Govee's LAN range)
SCENES_CHECK_S = 30.0      # how often the scene fetcher looks for work
SCENES_REFRESH_S = 6 * 3600.0   # a light's scene list, fetched again after this long...
SCENES_RETRY_S = 600.0          # ...or after this long when fetching it failed
_HEX6 = frozenset("0123456789abcdefABCDEF")
BLE_POLL_S = 30.0          # Bluetooth lights: how often they are asked for their state...
BLE_STALE_S = 100.0        # ...state unknown after this long without an answer...
BLE_SEARCH_S = 45.0        # ..."searching" this long after starting
BLE_BACKOFF_MAX_S = 120.0  # one that doesn't answer is asked less often, down to this (back within 2 min)


@dataclass
class LightConfig:
    id: str
    name: str
    kind: str             # "govee" | "govee-ble" | "apple"
    ip: str = ""          # govee: a fixed address...
    device: str = ""      # ...or its device id, and the address is found on the network
    shortcut: str = ""    # apple: a scene
    on: str = ""          # apple: a switch...
    off: str = ""         # ...made of two shortcuts
    sku: str = ""         # govee: the model ("H6008"); found by the scan when not given. govee-ble: its model
    scenes: tuple[str, ...] = ()   # govee: the scenes to offer, by name; empty: the first ones Govee lists
    address: str = ""     # govee-ble: the Bluetooth address
    dialect: str = ""     # govee-ble: "legacy" | "rgbic" | "rgbww" when the model table guesses wrong

    @property
    def is_scene(self) -> bool:
        return self.kind == "apple" and bool(self.shortcut)


def govee_message(cmd: str, data: dict[str, Any]) -> bytes:
    return json.dumps({"msg": {"cmd": cmd, "data": data}}, separators=(",", ":")).encode()


def colorwc_data(st: dict[str, Any]) -> dict[str, Any]:
    """The `colorwc` data for a state holding "kelvin" (a white) or "color" (r, g, b)."""
    if "kelvin" in st:
        return {"color": {"r": 0, "g": 0, "b": 0}, "colorTemInKelvin": st["kelvin"]}
    r, g, b = st["color"]
    return {"color": {"r": r, "g": g, "b": b}, "colorTemInKelvin": 0}


def ble_scene_id(code: int) -> str:
    """A Bluetooth light's built-in scene, as the board names it ("b0009")."""
    return f"b{code:04x}"


def normalize_device(device: str) -> str:
    """Govee device ids look like "1F:80:C5:32:32:36:72:4E"; compare them in one form."""
    return device.strip().upper().replace("-", ":")


def parse_govee_scan(raw: bytes) -> dict[str, str] | None:
    """A light's answer to a scan -> {"device": ..., "model": ...}, or None if it isn't one.

    The address the light reports is not used: the caller takes the address the
    answer came from, so a stray packet can't point commands somewhere else.
    """
    try:
        msg = json.loads(raw)["msg"]
        if msg["cmd"] != "scan":
            return None
        data = msg["data"]
        device = normalize_device(str(data["device"]))
        if not device or len(device) > 64:
            return None
        return {"device": device, "model": str(data.get("sku", "?"))[:32]}
    except (ValueError, KeyError, TypeError, AttributeError):
        return None


def parse_govee_status(raw: bytes) -> dict[str, Any] | None:
    """A light's status reply -> {"on": bool, "brightness": int} plus, when it says, its colour
    ("color": (r, g, b)) or white temperature ("kelvin": int); None if it isn't a status reply."""
    try:
        msg = json.loads(raw)["msg"]
        if msg["cmd"] != "devStatus":
            return None
        data = msg["data"]
        bri = data["brightness"]
        if isinstance(bri, float) and not math.isfinite(bri):   # json.loads accepts Infinity / NaN
            return None
        out: dict[str, Any] = {"on": bool(data["onOff"]), "brightness": max(0, min(100, int(bri)))}
    except (ValueError, KeyError, TypeError, OverflowError):
        return None
    color, kelvin = data.get("color"), data.get("colorTemInKelvin")
    if isinstance(kelvin, int) and not isinstance(kelvin, bool) and 1000 <= kelvin <= 10000:
        out["kelvin"] = kelvin          # white light: Govee reports 0 here when it shows a colour
    elif isinstance(color, dict) and all(isinstance(color.get(k), int) and not isinstance(color.get(k), bool)
                                         and 0 <= color[k] <= 255 for k in "rgb"):
        out["color"] = (color["r"], color["g"], color["b"])
    return out


SCAN_MESSAGE = govee_message("scan", {"account_topic": "reserve"})


_HOME_NETS = tuple(ipaddress.ip_network(n) for n in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"))


_addr_cache: tuple[float, list[str]] = (float("-inf"), [])
_addr_lock = threading.Lock()


def local_ipv4s(max_age: float = 60.0) -> list[str]:
    """This computer's home-network (RFC 1918) IPv4 addresses.

    Lights are only ever on a home network: VPN (Tailscale's 100.64/10), public,
    loopback and link-local addresses are left out, so the scan never goes there.
    Kept for `max_age` seconds: looking up the host name can block on a broken DNS.
    """
    global _addr_cache
    with _addr_lock:
        at, cached = _addr_cache
        if time.monotonic() - at < max_age:
            return list(cached)
        found = _find_local_ipv4s()
        _addr_cache = (time.monotonic(), found)
        return list(found)


def _find_local_ipv4s() -> list[str]:
    addrs: set[str] = set()
    try:
        addrs.update(info[4][0] for info in socket.getaddrinfo(socket.gethostname(), None, socket.AF_INET))
    except OSError:
        pass
    try:  # the address used for the default route (connect on UDP sends nothing)
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.connect(("192.0.2.1", 9))
            addrs.add(s.getsockname()[0])
    except OSError:
        pass
    out = []
    for a in addrs:
        try:
            if any(ipaddress.ip_address(a) in net for net in _HOME_NETS):
                out.append(a)
        except ValueError:
            pass
    return sorted(out)


def send_scan(sock: socket.socket, scan_addr: tuple[str, int]) -> int:
    """Send the scan on every network adapter; -> how many sends went out.

    The OS sends multicast through one adapter of its choosing. With a VPN
    (Tailscale, WireGuard…), Hyper-V or WSL adapters around, that is often not
    the one the lights are on, so ask through each address in turn.
    """
    try:
        multicast = socket.inet_aton(scan_addr[0])[0] >> 4 == 0xE
    except OSError:
        multicast = False
    sent = 0
    for local in (local_ipv4s() if multicast else []):
        try:
            sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(local))
            sock.sendto(SCAN_MESSAGE, scan_addr)
            sent += 1
        except OSError:
            pass  # that adapter can't send multicast; the others still can
    if multicast:
        try:  # back to the OS's choice for anything sent later
            sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton("0.0.0.0"))
        except OSError:
            pass
    if not sent:
        sock.sendto(SCAN_MESSAGE, scan_addr)
        sent = 1
    return sent


def govee_scan(timeout: float = 3.0, scan_addr: tuple[str, int] = GOVEE_SCAN,
               listen_port: int = GOVEE_LISTEN_PORT) -> list[dict[str, str]]:
    """Ask every Govee light on the network to identify itself.

    -> [{"ip", "model", "device"}]. Lights answer on port 4002, which the running
    companion also listens on, so answers can go to it instead: stop it first.
    """
    found: dict[str, dict[str, str]] = {}
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as listener, \
            socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sender:
        listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        listener.bind(("", listen_port))
        listener.settimeout(0.5)
        sender.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 2)
        send_scan(sender, scan_addr)
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            try:
                raw, addr = listener.recvfrom(4096)
            except socket.timeout:
                continue
            if info := parse_govee_scan(raw):
                found[info["device"]] = {"ip": addr[0], **info}
    return list(found.values())


class Lights:
    """Holds the lights from the config, their last known state, and acts on taps."""

    def __init__(self, configs: list[LightConfig], run_apple_shortcut: Callable[[str], None] | None = None,
                 control_port: int = GOVEE_CONTROL_PORT, listen_port: int = GOVEE_LISTEN_PORT,
                 scan_addr: tuple[str, int] = GOVEE_SCAN, cloud: GoveeCloud | None = None,
                 ble: govee_ble.BleLink | None = None) -> None:
        self.run_apple_shortcut = run_apple_shortcut
        self.cloud = cloud
        self.ble = ble
        self.control_port = control_port
        self.listen_port = listen_port
        self.scan_addr = scan_addr
        self.lights: list[LightConfig] = []
        for c in configs:
            if c.kind == "govee" and (c.ip or c.device):
                if c.device:
                    c.device = normalize_device(c.device)
                self.lights.append(c)
            elif c.kind == "govee-ble" and c.address:
                c.address = normalize_device(c.address)
                self.lights.append(c)
            elif c.kind == "apple" and (c.shortcut or (c.on and c.off)):
                if run_apple_shortcut:
                    self.lights.append(c)
                else:
                    log.warning("light %r: Apple Home shortcuts only work on a Mac", c.id)
            else:
                log.warning("light %r is missing settings (govee needs device or ip; govee-ble needs "
                            "address; apple needs shortcut, or on + off)", c.id)
        if len(self.lights) > MAX_LIGHTS:
            log.warning("the board shows %d lights; leaving out %s (the first ones in config.toml are kept)",
                        MAX_LIGHTS, ", ".join(repr(c.id) for c in self.lights[MAX_LIGHTS:]))
        self.lights = self.lights[:MAX_LIGHTS]
        self._state: dict[str, dict[str, Any]] = {}   # id -> {"on", "brightness", "at"}
        # id -> current address. A light set up by device id starts at its `ip`, if
        # given, and follows whatever address its scan answers come from.
        self._ip: dict[str, str] = {c.id: c.ip for c in self.lights if c.kind == "govee" and c.ip}
        # Scenes (cloud): id -> model, id -> what the board is offered, id -> when to fetch again.
        self._sku: dict[str, str] = {c.id: c.sku for c in self.lights if c.kind == "govee" and c.sku}
        self._scenes: dict[str, list[Scene]] = {}
        self._scenes_due: dict[str, float] = {}
        # Bluetooth: polling started (once), and per light the wait after failed reads.
        self._ble_polling = False
        self._ble_wait: dict[str, float] = {}
        self._ble_next: dict[str, float] = {}
        self._last_scan = float("-inf")
        self._started = time.monotonic()
        self._lock = threading.Lock()
        self._sock: socket.socket | None = None
        self._stop = threading.Event()

    @property
    def capabilities(self) -> set[str]:
        return {"lights"} if self.lights else set()

    # ---- network ----------------------------------------------------------
    def start(self) -> None:
        """Open the socket and start listening for, and asking for, light status."""
        if any(c.kind == "govee-ble" for c in self.lights) and not self._stop.is_set():
            self._start_ble()
        if self._sock or not any(c.kind == "govee" for c in self.lights):
            return
        self._started = time.monotonic()
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        # Windows reports an ICMP "port unreachable" (after a send to a light that is off)
        # as an error on the next recvfrom; switch that off.
        sio = getattr(socket, "SIO_UDP_CONNRESET", None)
        if sio is not None and hasattr(sock, "ioctl"):
            try:
                sock.ioctl(sio, False)
            except (OSError, ValueError):
                pass
        try:
            sock.bind(("", self.listen_port))
        except OSError as e:
            log.warning("can't listen for Govee status on port %d (%s); lights will show no state",
                        self.listen_port, e)
        sock.settimeout(0.5)
        try:
            sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 2)
        except OSError:
            pass
        self._sock = sock
        threading.Thread(target=self._listen, daemon=True).start()
        threading.Thread(target=self._poll, daemon=True).start()
        if self.cloud and any(c.kind == "govee" and c.device for c in self.lights):
            threading.Thread(target=self._scene_loop, daemon=True).start()

    def stop(self) -> None:
        self._stop.set()
        if self._sock:
            self._sock.close()
            self._sock = None
        if self.ble:
            self.ble.stop()

    # ---- Bluetooth ----------------------------------------------------------
    def _start_ble(self) -> None:
        """Once: start() runs again every time the board reconnects."""
        if self._ble_polling:
            return
        self._ble_polling = True
        if self.ble is None:
            if not govee_ble.bluetooth_available():
                log.warning("Bluetooth lights need the bluetooth extra: add --extra bluetooth to "
                            "your usual `uv sync` (it removes extras it isn't given)")
                return
            self.ble = govee_ble.BleLink()
        self.ble.start()
        threading.Thread(target=self._ble_poll, daemon=True).start()

    def _ble_poll(self) -> None:
        while not self._stop.is_set():
            now = time.monotonic()
            for c in self.lights:
                if c.kind == "govee-ble" and not self._stop.is_set() and now >= self._ble_next.get(c.id, 0.0):
                    self.read_ble(c)
            self._stop.wait(BLE_POLL_S)

    def read_ble(self, c: LightConfig) -> None:
        """Blocking (Bluetooth). Asks one light for its power, brightness and colour. One that doesn't
        answer is asked less and less often (up to every BLE_BACKOFF_MAX_S), so it can't keep the
        radio busy for the lights that are in range."""
        if not self.ble:
            return
        p = govee_ble.profile_for(c.sku, c.dialect)
        asked = time.monotonic()
        replies = self.ble.exchange(c.address, govee_ble.QUERIES)
        status = govee_ble.parse_status(replies or [], p)
        if "on" not in status:
            # Not answering: its state goes stale on its own.
            wait = min(BLE_BACKOFF_MAX_S, max(BLE_POLL_S, self._ble_wait.get(c.id, BLE_POLL_S / 2) * 2))
            self._ble_wait[c.id] = wait
            self._ble_next[c.id] = time.monotonic() + wait
            return
        self._ble_wait.pop(c.id, None)
        self._ble_next.pop(c.id, None)
        with self._lock:
            prev = self._state.get(c.id, {})
            if prev.get("at", float("-inf")) >= asked:
                return   # a tap was acknowledged while this was on its way: that is newer
            st: dict[str, Any] = {"on": status["on"], "brightness": status.get("brightness", prev.get("brightness", 100)),
                                  "mode": status.get("mode"), "at": time.monotonic()}
            if "color" in status or "kelvin" in status:
                st.update({k: status[k] for k in ("color", "kelvin") if k in status})
            elif status.get("mode") == govee_ble.RGBIC and prev.get("mode") == govee_ble.RGBIC:
                # An RGBIC light only says it shows one colour or white (an H6102 reads back
                # `15 01 00 00` for both), not which: the one it last acknowledged is still it.
                st.update({k: prev[k] for k in ("color", "kelvin") if k in prev})
            self._state[c.id] = st

    def _handle_ble(self, light: LightConfig, verb: str, arg: str, st: dict[str, Any]) -> bool:
        """A tap on a Bluetooth light: the frames, then the light's acks are its answer."""
        if not self.ble:
            raise ActionError("missing dependency")
        p = govee_ble.profile_for(light.sku, light.dialect)
        frames: list[bytes] = []
        if verb in ("toggle", "on", "off") and not arg:
            st["on"] = (not st["on"]) if verb == "toggle" else verb == "on"
            frames.append(govee_ble.power_frame(st["on"]))
        elif verb == "bri" and arg.isascii() and arg.isdigit() and len(arg) <= 3:
            st["brightness"] = max(1, min(100, int(arg)))
            frames.append(govee_ble.brightness_frame(st["brightness"], p))
        elif verb == "rgb" and len(arg) == 6 and set(arg) <= _HEX6:
            st.pop("kelvin", None)
            st["color"] = (int(arg[0:2], 16), int(arg[2:4], 16), int(arg[4:6], 16))
            st["mode"] = p.dialect
            frames.append(govee_ble.color_frame(st["color"], p))
        elif verb == "ct" and arg.isascii() and arg.isdigit() and len(arg) <= 5 and KELVIN_MIN <= int(arg) <= KELVIN_MAX:
            st.pop("color", None)
            st["kelvin"] = int(arg)
            st["mode"] = p.dialect
            frames.append(govee_ble.white_frame(st["kelvin"], p))
        elif verb == "scene":
            code = next((code for code in p.scenes.values() if ble_scene_id(code) == arg), None)
            if code is None:
                raise ActionError("unknown id")
            st.pop("color", None)
            st.pop("kelvin", None)
            st["mode"] = govee_ble.SCENE_MODE
            frames.append(govee_ble.scene_frame(code))
        else:
            log.warning("light %r can't do %r", light.id, f"{verb}:{arg}")
            return False
        if verb not in ("toggle", "on", "off") and not st["on"]:
            frames.insert(0, govee_ble.power_frame(True))   # brightness, colours and scenes light it up
            st["on"] = True
        replies = self.ble.exchange(light.address, frames)
        if replies is None:
            raise ActionError("not found")   # out of range, switched off at the wall, Bluetooth off
        if not all(govee_ble.acked(replies, f) for f in frames):
            return False
        # Every frame acknowledged by the light itself: that is its answer. It is reachable again,
        # so it goes back to the normal status reads.
        self._ble_wait.pop(light.id, None)
        self._ble_next.pop(light.id, None)
        with self._lock:
            self._state[light.id] = {**st, "at": time.monotonic()}
        return True

    def ip(self, light_id: str) -> str:
        """The light's current address, or "" while it hasn't been found."""
        with self._lock:
            return self._ip.get(light_id, "")

    def _send(self, light: LightConfig, cmd: str, data: dict[str, Any]) -> bool:
        ip = self.ip(light.id)
        if not ip:
            return False
        return self._sendto(govee_message(cmd, data), (ip, self.control_port), light.id)

    def _sendto(self, payload: bytes, addr: tuple[str, int], what: str) -> bool:
        sock = self._sock
        try:
            if sock:
                sock.sendto(payload, addr)
            else:  # not started (e.g. a one-off command): a throwaway socket will do
                with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
                    s.sendto(payload, addr)
            return True
        except OSError as e:
            log.warning("couldn't reach %s at %s: %s", what, addr[0], e)
            return False

    def _scan(self) -> None:
        # From a socket of its own: send_scan changes the multicast adapter, which must
        # not touch the listening socket. Lights answer on port 4002 whatever the source port.
        if not self._sock:
            return
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
                s.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 2)
                send_scan(s, self.scan_addr)
        except OSError as e:
            log.warning("couldn't send the Govee scan: %s", e)

    def _listen(self) -> None:
        while not self._stop.is_set():
            sock = self._sock
            if not sock:
                return
            try:
                raw, addr = sock.recvfrom(4096)
            except socket.timeout:
                continue
            except ConnectionResetError:
                continue        # Windows: an earlier send got "port unreachable"
            except OSError:
                return
            try:
                self._received(raw, addr[0])
            except Exception as e:      # one odd packet from the LAN must not end the listener
                log.debug("ignoring a bad Govee packet: %s", e)

    def _received(self, raw: bytes, ip: str) -> None:
        if found := parse_govee_scan(raw):
            moved = []
            with self._lock:
                for c in self.lights:
                    if c.kind != "govee" or c.device != found["device"]:
                        continue
                    if not c.sku and found["model"] != "?":
                        self._sku[c.id] = found["model"]
                    if self._ip.get(c.id) != ip:
                        log.info("light %r is at %s", c.id, ip)
                        self._ip[c.id] = ip
                        moved.append(c)
            for c in moved:   # its state now, not at the next poll
                self._send(c, "devStatus", {})
            return
        status = parse_govee_status(raw)
        if not status:
            return
        with self._lock:
            for c in self.lights:
                if c.kind == "govee" and self._ip.get(c.id) == ip:
                    self._state[c.id] = {**status, "at": time.monotonic()}

    def _needs_scan(self, now: float) -> bool:
        """Scan often while a light set up by device id is missing or silent, else now and then."""
        found = [c for c in self.lights if c.kind == "govee" and c.device]
        if not found:
            return False
        with self._lock:
            lost = any(c.id not in self._ip or now - self._state.get(c.id, {}).get("at", float("-inf")) > STALE_S
                       for c in found)
        return now - self._last_scan >= (LOST_SCAN_S if lost else SCAN_S)

    def _poll(self) -> None:
        while not self._stop.is_set():
            now = time.monotonic()
            if self._needs_scan(now):
                self._last_scan = now
                self._scan()
            for c in self.lights:
                if c.kind == "govee":
                    self._send(c, "devStatus", {})
            self._stop.wait(POLL_S)

    def _scene_loop(self) -> None:
        while not self._stop.is_set():
            self.fetch_scenes(time.monotonic())
            self._stop.wait(SCENES_CHECK_S)

    def fetch_scenes(self, now: float) -> None:
        """Blocking (network). Fetches the scene list of each light that is due and whose model is
        known; a failure is logged and tried again later, keeping the list the board already has."""
        if not self.cloud:
            return
        for c in self.lights:
            with self._lock:
                sku = self._sku.get(c.id, "")
                due = self._scenes_due.get(c.id, float("-inf"))
            if c.kind != "govee" or not c.device or not sku or now < due:
                continue
            try:
                picked = pick_scenes(self.cloud.scenes(sku, c.device), list(c.scenes))
            except Exception as e:   # network, bad key, rate limit: keep what we had
                log.warning("couldn't get the scenes of light %r from Govee: %s", c.id, e)
                with self._lock:
                    self._scenes_due[c.id] = now + SCENES_RETRY_S
                continue
            if c.scenes and len(picked) < len(c.scenes):
                log.warning("light %r: only %d of its %d configured scenes exist in Govee",
                            c.id, len(picked), len(c.scenes))
            with self._lock:
                self._scenes[c.id] = picked
                self._scenes_due[c.id] = now + SCENES_REFRESH_S

    # ---- what the board sees ------------------------------------------------
    def payload(self) -> dict[str, Any]:
        out = []
        now = time.monotonic()
        with self._lock:
            for c in self.lights:
                if c.is_scene:
                    out.append({"id": c.id, "name": c.name, "kind": "scene"})
                    continue
                st = self._state.get(c.id)
                item: dict[str, Any] = {"id": c.id, "name": c.name, "kind": "light", "on": None,
                                        "can_on_off": True}
                govee = c.kind in ("govee", "govee-ble")
                stale_s, search_s = (BLE_STALE_S, BLE_SEARCH_S) if c.kind == "govee-ble" else (STALE_S, SEARCH_S)
                if govee:
                    item["can_color"] = True
                if c.kind == "govee-ble":
                    item["via"] = "bluetooth"   # the board then suggests checking Bluetooth, not LAN Control
                if c.kind == "apple":
                    pass  # what was last sent isn't the light's state: it stays unknown
                elif st and now - st["at"] < stale_s:
                    item["on"] = st["on"]
                    item["brightness"] = st["brightness"]
                    if "kelvin" in st:
                        item["kelvin"] = max(KELVIN_MIN, min(KELVIN_MAX, st["kelvin"]))
                    elif "color" in st:
                        item["color"] = "#{:02X}{:02X}{:02X}".format(*st["color"])
                elif govee:
                    # Not "unverifiable" like an Apple light: this one would answer if it could.
                    searching = st is None and now - self._started < search_s
                    item["link"] = "searching" if searching else "unreachable"
                if c.kind == "govee-ble":
                    ble_scenes = govee_ble.profile_for(c.sku, c.dialect).scenes
                    if ble_scenes:
                        item["scenes"] = [{"id": ble_scene_id(code), "name": name}
                                          for name, code in ble_scenes.items()]
                elif scenes := self._scenes.get(c.id):
                    item["scenes"] = [{"id": s.sid, "name": s.name} for s in scenes]
                out.append(item)
        return {"lights": out}

    # ---- taps from the board --------------------------------------------------
    def not_found(self, action: str) -> bool:
        """True when the action names a Govee light whose address isn't known yet."""
        light_id = action.partition(":")[0]
        light = next((c for c in self.lights if c.id == light_id), None)
        return bool(light and light.kind == "govee" and not self.ip(light.id))

    def handle(self, action: str) -> bool:
        """action is "<id>:toggle", "<id>:on", "<id>:off", "<id>:bri:<0-100>", "<id>:run",
        "<id>:rgb:RRGGBB", "<id>:ct:<kelvin>" or "<id>:scene:<scene id>".

        Returns False when there is no such light, it can't do that (nothing sent),
        or sending / running it failed. A scene that can't be started raises ActionError.
        """
        light_id, _, rest = action.partition(":")
        light = next((c for c in self.lights if c.id == light_id), None)
        if not light:
            log.warning("board asked for unknown light %r", light_id)
            return False
        verb, _, arg = rest.partition(":")
        with self._lock:
            st = dict(self._state.get(light.id) or {"on": False, "brightness": 100})

        if light.kind == "govee-ble":
            return self._handle_ble(light, verb, arg, st)
        if light.kind == "govee" and not self.ip(light.id):
            log.warning("light %r hasn't been found on the network yet (is LAN Control on?)", light.id)
            return False
        if verb == "run" and light.is_scene:
            return self._apple(light.shortcut)
        if verb in ("toggle", "on", "off") and not arg and not light.is_scene:
            st["on"] = (not st["on"]) if verb == "toggle" else verb == "on"
            if light.kind == "govee":
                sent = self._send(light, "turn", {"value": 1 if st["on"] else 0})
            else:
                sent = self._apple(light.on if st["on"] else light.off)
            if not sent:
                return False
        # isascii: str.isdigit() accepts "²" and other digits int() rejects, which used
        # to raise out of here and take the whole connection down.
        elif verb == "bri" and light.kind == "govee" and arg.isascii() and arg.isdigit() and len(arg) <= 3:
            st["brightness"] = max(1, min(100, int(arg)))
            st["on"] = True
            if not self._send(light, "brightness", {"value": st["brightness"]}):
                return False
        elif verb in ("rgb", "ct") and light.kind == "govee":
            if verb == "rgb" and len(arg) == 6 and set(arg) <= _HEX6:
                st.pop("kelvin", None)
                st["color"] = (int(arg[0:2], 16), int(arg[2:4], 16), int(arg[4:6], 16))
            elif (verb == "ct" and arg.isascii() and arg.isdigit() and len(arg) <= 5
                  and KELVIN_MIN <= int(arg) <= KELVIN_MAX):
                st.pop("color", None)
                st["kelvin"] = int(arg)
            else:
                log.warning("light %r can't do %r", light.id, rest)
                return False
            # A colour sent to a light that is off isn't seen: switch it on first.
            if not st["on"] and not self._send(light, "turn", {"value": 1}):
                return False
            st["on"] = True
            if not self._send(light, "colorwc", colorwc_data(st)):
                return False
        elif verb == "scene" and light.kind == "govee":
            with self._lock:
                scenes, sku = self._scenes.get(light.id, []), self._sku.get(light.id, "")
            scene = next((s for s in scenes if s.sid == arg), None)
            if not self.cloud or not scene:
                log.warning("light %r has no scene %r", light.id, arg)
                # A list the board showed before a refresh, or no Govee key: say which.
                raise ActionError("unknown id" if self.cloud else "not configured")
            self.cloud.run_scene(sku, light.device, scene)
            return True   # the light reports no scene: its next status says the rest
        else:
            log.warning("light %r can't do %r", light.id, rest)
            return False
        # Govee: show the new state at once; the light's own report confirms it within
        # seconds. It keeps the time of its last report, so tapping a light that has
        # stopped answering doesn't make it look reachable (or switched).
        # Apple: remembered only so the next "toggle" (older boards) runs the other shortcut.
        now = time.monotonic()
        with self._lock:
            prev = self._state.get(light.id)
            if light.kind == "apple":
                self._state[light.id] = {**st, "at": now}
            elif prev and now - prev["at"] < STALE_S:
                self._state[light.id] = {**st, "at": prev["at"]}
        return True

    def _apple(self, shortcut: str) -> bool:
        """Start the shortcut; False (logged) when it couldn't be started."""
        try:
            if self.run_apple_shortcut:
                self.run_apple_shortcut(shortcut)
            return True
        except Exception as e:
            log.warning("shortcut %r failed: %s", shortcut, e)
            return False

    # ---- getting someone's attention ----------------------------------------------
    def alert(self, light_ids: list[str], rgb: tuple[int, int, int] = ALERT_RGB, hold_s: float = ALERT_HOLD_S,
              sleep: Callable[[float], None] = time.sleep) -> list[str]:
        """Turns these Govee lights `rgb` (orange) for `hold_s` seconds, then puts each back: its
        own colour or white temperature, and off again if it was off (brightness untouched).
        Blocking, `hold_s` and a bit. A light whose state or colour isn't known (not answering,
        an Apple light) is left alone: it couldn't be put back. Returns the ids that changed."""
        now = time.monotonic()
        go: list[tuple[LightConfig, dict[str, Any]]] = []
        with self._lock:
            for lid in light_ids:
                light = next((c for c in self.lights if c.id == lid and c.kind == "govee" and not c.is_scene), None)
                st = self._state.get(lid)
                if (light and st and now - st["at"] < STALE_S and self._ip.get(lid)   # (ip() takes the lock)
                        and ("color" in st or "kelvin" in st)):
                    go.append((light, dict(st)))

        colour_of = colorwc_data

        def put_back() -> None:
            for light, st in go:
                self._send(light, "colorwc", colour_of(st))
                if not st["on"]:
                    self._send(light, "turn", {"value": 0})

        for light, st in go:
            if not st["on"]:
                self._send(light, "turn", {"value": 1})
            self._send(light, "colorwc", colour_of({"color": rgb}))
        sleep(hold_s)
        put_back()
        sleep(1.0)
        put_back()   # once more: Govee drops a UDP command now and then
        return [light.id for light, _ in go]
