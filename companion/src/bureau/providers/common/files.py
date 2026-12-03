"""Private state files: written atomically, readable by the owner only (0600 on POSIX)."""

from __future__ import annotations

import os
from pathlib import Path


def write_private(path: Path, text: str) -> None:
    """Writes `text` to `path` through a temp file and os.replace. Raises OSError."""
    tmp = path.with_name(path.name + ".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        f = os.fdopen(fd, "w", encoding="utf-8")
    except BaseException:
        os.close(fd)
        raise
    with f:
        f.write(text)
    if os.name != "nt":
        os.chmod(tmp, 0o600)        # an older temp file keeps its mode through O_CREAT
    os.replace(tmp, path)
