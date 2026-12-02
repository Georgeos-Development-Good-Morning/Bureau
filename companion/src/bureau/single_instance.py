"""One companion per computer: `bureau run` and `bureau tray` both take this lock.

Two companions on one board keep replacing each other (the board's `replaced` / `busy`
errors), and autostart plus a tray started by hand would be exactly that. The lock is an
OS-level lock on `companion.lock` in the config directory: it is released by the OS when
the process dies, however it dies, so it is never left stale.
Standard library only.
"""

from __future__ import annotations

import os
import stat
import sys
from pathlib import Path
from typing import IO

from .paths import config_dir

LOCK_NAME = "companion.lock"


class InstanceLock:
    def __init__(self, path: Path | None = None) -> None:
        self.path = path or config_dir() / LOCK_NAME
        self._file: IO[bytes] | None = None

    def acquire(self) -> bool:
        """True when this process now holds the lock; False when another companion has it."""
        if self._file is not None:
            return True
        self.path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        if self.path.is_symlink():
            raise OSError("the companion lock file is a symlink")
        fd = os.open(self.path, os.O_RDWR | os.O_CREAT | getattr(os, "O_NOFOLLOW", 0)
                     | getattr(os, "O_BINARY", 0), 0o600)
        f = os.fdopen(fd, "r+b")
        try:
            existing = self.path.lstat()
            if not stat.S_ISREG(existing.st_mode) or not os.path.samestat(existing, os.fstat(fd)):
                raise OSError("the companion lock file changed while opening it")
        except OSError:
            f.close()
            raise
        try:
            _lock(f)
        except OSError:
            f.close()
            return False
        try:
            f.seek(0)
            f.truncate()
            f.write(str(os.getpid()).encode())   # held by the OS until the descriptor closes
            f.flush()
        except OSError:
            f.close()
            raise
        self._file = f
        return True

    def release(self) -> None:
        f, self._file = self._file, None
        if f is not None:
            try:
                _unlock(f)
            except OSError:
                pass
            f.close()

    def __enter__(self) -> "InstanceLock":
        return self

    def __exit__(self, *exc) -> None:
        self.release()


if sys.platform == "win32":
    import msvcrt

    def _lock(f: IO[bytes]) -> None:
        f.seek(0)
        msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)

    def _unlock(f: IO[bytes]) -> None:
        f.seek(0)
        msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)
else:
    import fcntl

    def _lock(f: IO[bytes]) -> None:
        fcntl.flock(f.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)

    def _unlock(f: IO[bytes]) -> None:
        fcntl.flock(f.fileno(), fcntl.LOCK_UN)


ALREADY_RUNNING = ("another Bureau companion is already running on this computer "
                   "(`bureau run` or the tray icon). Stop it first; two companions on one board "
                   "keep replacing each other.")
