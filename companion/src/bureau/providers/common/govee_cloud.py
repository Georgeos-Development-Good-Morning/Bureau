"""Govee's cloud API, for the one thing the LAN protocol can't do: scenes.

Colours, whites, brightness and on/off go straight to the light over the local network
(lights.py). Scenes (Sunrise, Aurora, the user's own DIY scenes) only exist in Govee's
cloud, so a light's scenes are listed and started through the Govee developer API:
https://developer.govee.com/reference/get-light-scene

Needs an API key (Govee Home app > Profile > Settings > Apply for API Key), kept in the
OS keychain (`bureau set-govee-key`). Without one the lights simply have no scenes.
"""

from __future__ import annotations

import hashlib
import json
import logging
import urllib.error
import uuid
from dataclasses import dataclass
from typing import Any, Callable

from ..base import ActionError
from .net import http_message, open_http, read_http_body

log = logging.getLogger(__name__)

API = "https://openapi.api.govee.com/router/api/v1"
MAX_BYTES = 1 << 20      # a model with every scene Govee has is well under this
MAX_SCENES = 8           # what the board shows per light
NAME_MAX = 64            # characters; the board cuts it shorter
TIMEOUT_S = 8.0          # under the companion's 10 s action timeout
SCENE_INSTANCES = ("diyScene", "lightScene")   # the user's own first


@dataclass(frozen=True)
class Scene:
    name: str
    instance: str        # "lightScene" | "diyScene"
    value: Any           # passed back to Govee exactly as it gave it ({"id":…, "paramId":…} or a number)

    @property
    def sid(self) -> str:
        """The id the board names it by: the same scene keeps it when Govee's list changes,
        so a tap on a list the board showed before a refresh can't start a different scene."""
        key = self.instance + json.dumps(self.value, sort_keys=True, separators=(",", ":"))
        return "s" + hashlib.sha256(key.encode()).hexdigest()[:6]


def parse_scenes(reply: Any) -> list[Scene]:
    """A /device/scenes or /device/diy-scenes reply -> its scenes; [] for anything unexpected."""
    out: list[Scene] = []
    try:
        caps = reply["payload"]["capabilities"]
    except (KeyError, TypeError):
        return out
    if not isinstance(caps, list):
        return out
    for cap in caps:
        if not isinstance(cap, dict) or cap.get("type") != "devices.capabilities.dynamic_scene":
            continue
        instance = cap.get("instance")
        if instance not in SCENE_INSTANCES:
            continue
        params = cap.get("parameters")
        options = params.get("options") if isinstance(params, dict) else None
        if not isinstance(options, list):
            continue
        for opt in options:
            if not isinstance(opt, dict):
                continue
            name, value = opt.get("name"), opt.get("value")
            if not isinstance(name, str) or not name.strip():
                continue
            if isinstance(value, bool) or not isinstance(value, (int, dict)):
                continue
            out.append(Scene(name.strip()[:NAME_MAX], instance, value))
    return out


def pick_scenes(available: list[Scene], wanted: list[str]) -> list[Scene]:
    """The scenes the board shows: the ones named in the config (in that order, matched without
    regard to case), else the user's DIY scenes and then Govee's, up to MAX_SCENES."""
    if not wanted:
        ordered = sorted(available, key=lambda s: SCENE_INSTANCES.index(s.instance))
        return ordered[:MAX_SCENES]
    by_name: dict[str, Scene] = {}
    for s in sorted(available, key=lambda s: SCENE_INSTANCES.index(s.instance)):
        by_name.setdefault(s.name.casefold(), s)
    out = []
    for name in wanted:
        s = by_name.get(name.strip().casefold())
        if s and s not in out:
            out.append(s)
    return out[:MAX_SCENES]


class GoveeCloud:
    def __init__(self, api_key: str, opener: Callable[..., Any] | None = None) -> None:
        self.api_key = api_key
        self._open = opener

    def _call(self, path: str, payload: dict[str, Any]) -> Any:
        body = json.dumps({"requestId": str(uuid.uuid4()), "payload": payload}).encode()
        req = http_message(API + path, "POST", body, {
            "Govee-API-Key": self.api_key,
            "Content-Type": "application/json",
        })
        try:
            if self._open is None:
                with open_http(req, TIMEOUT_S, allow_redirects=False) as (resp, deadline):
                    raw = read_http_body(resp, deadline, MAX_BYTES, req.full_url)
            else:
                with self._open(req, timeout=TIMEOUT_S) as resp:
                    raw = resp.read(MAX_BYTES + 1)
        except urllib.error.HTTPError as e:
            e.close()
            if e.code == 429:
                raise ActionError("too soon") from None
            if e.code in (401, 403):
                raise ActionError("permission denied") from None
            raise ActionError("failed") from None
        if len(raw) > MAX_BYTES:
            raise ValueError("Govee reply too large")
        reply = json.loads(raw)
        code = reply.get("code") if isinstance(reply, dict) else None
        if code != 200:
            raise ActionError("too soon" if code == 429 else "failed")
        return reply

    def scenes(self, sku: str, device: str) -> list[Scene]:
        """Blocking (network). Every scene the light has: its DIY scenes, then Govee's."""
        target = {"sku": sku, "device": device}
        found = parse_scenes(self._call("/device/diy-scenes", target))
        return found + parse_scenes(self._call("/device/scenes", target))

    def run_scene(self, sku: str, device: str, scene: Scene) -> None:
        """Blocking (network). Raises ActionError (a reason for the board) when Govee refuses."""
        self._call("/device/control", {"sku": sku, "device": device, "capability": {
            "type": "devices.capabilities.dynamic_scene", "instance": scene.instance, "value": scene.value}})
