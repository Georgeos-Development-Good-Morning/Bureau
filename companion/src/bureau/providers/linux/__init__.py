"""Linux providers. Not a target yet, but this keeps the app (and CI) running there."""

from __future__ import annotations

import subprocess
from shutil import which

from ..base import ActionError
from ..common.shortcuts import BaseShortcutRunner


class LinuxShortcuts(BaseShortcutRunner):
    def open_app(self, target: str) -> None:
        subprocess.Popen(["xdg-open", target] if "/" in target else [target])

    def lock(self) -> None:
        exe = which("loginctl", path="/usr/bin:/bin")
        if not exe:
            raise ActionError("not supported")
        try:
            result = subprocess.run([exe, "lock-session"], timeout=2, stdin=subprocess.DEVNULL,
                                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except (OSError, subprocess.TimeoutExpired):
            raise ActionError("failed") from None
        if result.returncode != 0:
            raise ActionError("failed")
