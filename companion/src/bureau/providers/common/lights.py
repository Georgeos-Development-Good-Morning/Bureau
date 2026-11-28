"""Smart lights for the board's Lights tab.

Two kinds, both set up in config.toml:

- govee: Govee lights, controlled directly over the local network (Govee's
  "LAN Control", which has to be switched on for each light in the Govee Home
  app). No account or key. The light also reports whether it is on.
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


@dataclass
class LightConfig:
    id: str
    name: str
    kind: str             # "govee" | "apple"
    ip: str = ""          # govee: a fixed address...
    device: str = ""      # ...or its device id, and the address is found on the network
    shortcut: str = ""    # apple: a scene
    on: str = ""          # apple: a switch...
    off: str = ""         # ...made of two shortcuts

    @property
    def is_scene(self) -> bool:
        return self.kind == "apple" and bool(self.shortcut)


def govee_message(cmd: str, data: dict[str, Any]) -> bytes:
    return json.dumps({"msg": {"cmd": cmd, "data": data}}, separators=(",", ":")).encode()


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
                 scan_addr: tuple[str, int] = GOVEE_SCAN) -> None:
        self.run_apple_shortcut = run_apple_shortcut
        self.control_port = control_port
        self.listen_port = listen_port
        self.scan_addr = scan_addr
        self.lights: list[LightConfig] = []
        for c in configs:
            if c.kind == "govee" and (c.ip or c.device):
                if c.device:
                    c.device = normalize_device(c.device)
                self.lights.append(c)
            elif c.kind == "apple" and (c.shortcut or (c.on and c.off)):
                if run_apple_shortcut:
                    self.lights.append(c)
                else:
                    log.warning("light %r: Apple Home shortcuts only work on a Mac", c.id)
            else:
                log.warning("light %r is missing settings (govee needs device or ip; "
                            "apple needs shortcut, or on + off)", c.id)
        self.lights = self.lights[:MAX_LIGHTS]
        self._state: dict[str, dict[str, Any]] = {}   # id -> {"on", "brightness", "at"}
        # id -> current address. A light set up by device id starts at its `ip`, if
        # given, and follows whatever address its scan answers come from.
        self._ip: dict[str, str] = {c.id: c.ip for c in self.lights if c.kind == "govee" and c.ip}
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

    def stop(self) -> None:
        self._stop.set()
        if self._sock:
            self._sock.close()
            self._sock = None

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
                    if c.kind == "govee" and c.device == found["device"] and self._ip.get(c.id) != ip:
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
                if c.kind == "apple":
                    pass  # what was last sent isn't the light's state: it stays unknown
                elif st and now - st["at"] < STALE_S:
                    item["on"] = st["on"]
                    if c.kind == "govee":
                        item["brightness"] = st["brightness"]
                elif c.kind == "govee":
                    # Not "unverifiable" like an Apple light: this one would answer if it could.
                    searching = st is None and now - self._started < SEARCH_S
                    item["link"] = "searching" if searching else "unreachable"
                out.append(item)
        return {"lights": out}

    # ---- taps from the board --------------------------------------------------
    def not_found(self, action: str) -> bool:
        """True when the action names a Govee light whose address isn't known yet."""
        light_id = action.partition(":")[0]
        light = next((c for c in self.lights if c.id == light_id), None)
        return bool(light and light.kind == "govee" and not self.ip(light.id))

    def handle(self, action: str) -> bool:
        """action is "<id>:toggle", "<id>:on", "<id>:off", "<id>:bri:<0-100>" or "<id>:run".

        Returns False when there is no such light, it can't do that (nothing sent),
        or sending / running it failed.
        """
        light_id, _, rest = action.partition(":")
        light = next((c for c in self.lights if c.id == light_id), None)
        if not light:
            log.warning("board asked for unknown light %r", light_id)
            return False
        verb, _, arg = rest.partition(":")
        with self._lock:
            st = dict(self._state.get(light.id) or {"on": False, "brightness": 100})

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

        def colour_of(st: dict[str, Any]) -> dict[str, Any]:
            if "kelvin" in st:
                return {"color": {"r": 0, "g": 0, "b": 0}, "colorTemInKelvin": st["kelvin"]}
            r, g, b = st["color"]
            return {"color": {"r": r, "g": g, "b": b}, "colorTemInKelvin": 0}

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
