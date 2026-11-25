"""Where Bureau keeps its files. Standard library only: the Claude Code hooks
import this on every prompt, so it must stay cheap."""

from __future__ import annotations

import os
import sys
from pathlib import Path


def config_dir() -> Path:
    if env := os.environ.get("BUREAU_CONFIG_DIR"):
        return Path(env)
    if sys.platform == "win32":
        return Path(os.environ.get("APPDATA", Path.home() / "AppData" / "Roaming")) / "bureau"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / "bureau"
    return Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config")) / "bureau"


def claude_spool_dir() -> Path:
    """Where Claude Code's hooks drop events for the companion to pick up."""
    return config_dir() / "claude-spool"
