"""Where Bureau keeps its files. Standard library only: the Claude Code hooks
import this on every prompt, so it must stay cheap."""

from __future__ import annotations

import os
import sys
import tempfile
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


def atomic_write_bytes(path: Path, data: bytes, *, mode: int = 0o600) -> None:
    """Replace a file after writing it completely through a private, exclusive temporary file."""
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    tmp = None
    try:
        with tempfile.NamedTemporaryFile(dir=path.parent, prefix=f".{path.name}.",
                                         suffix=".tmp", delete=False) as f:
            tmp = Path(f.name)
            if os.name == "posix":
                os.fchmod(f.fileno(), mode)
            f.write(data)
        os.replace(tmp, path)
    finally:
        if tmp is not None:
            tmp.unlink(missing_ok=True)


def atomic_write_text(path: Path, text: str, *, mode: int = 0o600, encoding: str = "utf-8") -> None:
    atomic_write_bytes(path, text.encode(encoding), mode=mode)
