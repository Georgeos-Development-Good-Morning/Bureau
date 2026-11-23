"""Linux providers. Not a target yet, but this keeps the app (and CI) running there."""

from __future__ import annotations

import subprocess

from ..common.shortcuts import BaseShortcutRunner


class LinuxShortcuts(BaseShortcutRunner):
    def open_app(self, target: str) -> None:
        subprocess.Popen(["xdg-open", target] if "/" in target else [target])

    def lock(self) -> None:
        subprocess.Popen(["loginctl", "lock-session"])
