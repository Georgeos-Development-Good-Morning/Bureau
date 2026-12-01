"""The Claude Code side of the `claude` integration: `bureau claude-hook` and
`bureau claude-statusline`.

Claude Code runs these on every prompt, tool call and status-line refresh, so
this module uses the standard library only and imports as little as it can.

Each run writes at most one small JSON file into the spool directory (see
paths.claude_spool_dir); the companion drains it (providers/common/claude.py).
There is no network listener. Only a whitelist of fields is ever written: the
event name, the first 8 hex characters of the session id, the last component
of the working directory, the notification type, the tool name, the agent's
name (sent by other AI tools that feed this hook, e.g. omp; Claude Code sends
none), the rate-limit numbers and, on Windows, the process ids of the hook's parents (up to
the desktop shell), so "Show on PC" can find the session's terminal window. Prompt text, tool arguments, tool output,
transcript paths and messages are never written, whatever the caller sends.

Spool file (one event per file, at most MAX_FILE_BYTES):

    {"v": 1, "ts": 1764000000.5, "event": "PermissionRequest",
     "session": "3f2a91c0", "project": "bureau", "tool": "Bash"}
    {"v": 1, "ts": 1764000000.5, "event": "StatusLine", "session": "3f2a91c0",
     "project": "bureau",
     "rate_limits": {"five_hour": {"pct": 42.0, "resets_at": 1764007200},
                     "seven_day": {"pct": 18.0, "resets_at": 1764400000}}}
"""

from __future__ import annotations

import json
import math
import os
import random
import sys
import time
from pathlib import Path
from typing import Any, BinaryIO, Callable

SPOOL_VERSION = 1
MAX_FILE_BYTES = 4096          # the companion ignores bigger files
MAX_AGE_S = 30 * 60            # ...and older ones
MAX_STDIN_BYTES = 8 << 20      # a hook's stdin can carry a whole tool output; bigger is dropped
PROJECT_MAX_BYTES = 31
TOOL_MAX_BYTES = 23             # the board keeps 23 bytes (detail[24])
AGENT_MAX_BYTES = 15            # which AI tool the session belongs to; the board keeps 15 (agent[16])
PRUNE_ONE_IN = 50              # hooks also clear stale files now and then (companion not running)

HOOK_EVENTS = frozenset({
    "SessionStart", "SessionEnd", "UserPromptSubmit", "PermissionRequest",
    "PostToolUse", "Notification", "Stop", "SubagentStop",
})
STATUS_EVENT = "StatusLine"
# Events that carry the process chain: not PostToolUse (after every tool call: it would cost a
# process snapshot each time), nor the ones that end a session.
PIDS_EVENTS = frozenset({"SessionStart", "UserPromptSubmit", "PermissionRequest", "Notification", "Stop"})
PIDS_MAX = 12
# Where the walk up the parents stops: above these is the desktop, not a terminal.
_DESKTOP_EXES = frozenset({"explorer.exe", "winlogon.exe", "services.exe", "wininit.exe", "userinit.exe",
                           "svchost.exe", "csrss.exe", "smss.exe", "system"})
WINDOWS = ("five_hour", "seven_day")
_HEX = frozenset("0123456789abcdef")


# ---- field cleaning ---------------------------------------------------------
def clip_utf8(text: str, max_bytes: int) -> str:
    """Printable text, at most max_bytes of UTF-8, never cut inside a character."""
    text = "".join(c for c in text if c.isprintable()).strip()
    data = text.encode("utf-8", errors="ignore")
    if len(data) <= max_bytes:
        return data.decode("utf-8")
    return data[:max_bytes].decode("utf-8", errors="ignore").rstrip()


def session_id8(value: Any) -> str | None:
    """First 8 hex characters of a session id (a UUID), or None."""
    if not isinstance(value, str):
        return None
    head = value.strip().lower()[:8]
    return head if len(head) == 8 and set(head) <= _HEX else None


def project_name(cwd: Any) -> str | None:
    """Last path component of a working directory (POSIX or Windows), ≤ 31 bytes."""
    if not isinstance(cwd, str):
        return None
    last = cwd.replace("\\", "/").rstrip("/").rsplit("/", 1)[-1]
    return clip_utf8(last, PROJECT_MAX_BYTES) or None


def _token(value: Any, max_bytes: int) -> str | None:
    if not isinstance(value, str):
        return None
    return clip_utf8(value, max_bytes) or None


def _number(value: Any) -> float | None:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    value = float(value)
    return value if math.isfinite(value) else None


def rate_limits(raw: Any) -> dict[str, dict[str, float]] | None:
    """The status line's rate_limits, reduced to {window: {pct, resets_at}}; None if no window."""
    if not isinstance(raw, dict):
        return None
    out = {}
    for window in WINDOWS:
        w = raw.get(window)
        if not isinstance(w, dict):
            continue
        pct, resets = _number(w.get("used_percentage")), _number(w.get("resets_at"))
        if pct is None or resets is None or resets <= 0:
            continue
        if resets > 1e11:                   # milliseconds, not seconds
            resets /= 1000.0
        out[window] = {"pct": min(100.0, max(0.0, pct)), "resets_at": resets}
    return out or None


def process_chain(limit: int = PIDS_MAX) -> list[int]:
    """Process ids of this process's parents, nearest first, up to (not including) the
    desktop shell. Windows only (`[]` elsewhere or on any failure): "Show on PC" looks for the
    session's terminal window among them. Standard library only (ctypes)."""
    if sys.platform != "win32":
        return []
    try:
        import ctypes
        from ctypes import wintypes

        class ProcessEntry(ctypes.Structure):
            _fields_ = [("dwSize", wintypes.DWORD), ("cntUsage", wintypes.DWORD),
                        ("th32ProcessID", wintypes.DWORD), ("th32DefaultHeapID", ctypes.c_size_t),
                        ("th32ModuleID", wintypes.DWORD), ("cntThreads", wintypes.DWORD),
                        ("th32ParentProcessID", wintypes.DWORD), ("pcPriClassBase", ctypes.c_long),
                        ("dwFlags", wintypes.DWORD), ("szExeFile", ctypes.c_wchar * 260)]

        k32 = ctypes.WinDLL("kernel32", use_last_error=True)
        k32.CreateToolhelp32Snapshot.restype = ctypes.c_void_p
        k32.CreateToolhelp32Snapshot.argtypes = [wintypes.DWORD, wintypes.DWORD]
        k32.Process32FirstW.argtypes = k32.Process32NextW.argtypes = [ctypes.c_void_p, ctypes.POINTER(ProcessEntry)]
        k32.CloseHandle.argtypes = [ctypes.c_void_p]
        snap = k32.CreateToolhelp32Snapshot(0x2, 0)       # TH32CS_SNAPPROCESS
        if not snap or snap == ctypes.c_void_p(-1).value:
            return []
        table: dict[int, tuple[int, str]] = {}
        try:
            entry = ProcessEntry()
            entry.dwSize = ctypes.sizeof(ProcessEntry)
            ok = k32.Process32FirstW(snap, ctypes.byref(entry))
            while ok:
                table[entry.th32ProcessID] = (entry.th32ParentProcessID, entry.szExeFile.lower())
                ok = k32.Process32NextW(snap, ctypes.byref(entry))
        finally:
            k32.CloseHandle(snap)
        chain: list[int] = []
        pid = table.get(os.getpid(), (0, ""))[0]
        while pid and pid in table and pid not in chain and len(chain) < limit:
            parent, exe = table[pid]
            if exe in _DESKTOP_EXES:
                break
            chain.append(pid)
            pid = parent
        return chain
    except Exception:       # noqa: BLE001 - a hook must never get in Claude's way
        return []


def hook_event(obj: Any, now: float, chain: Callable[[], list[int]] | None = None) -> dict[str, Any] | None:
    """A hook's stdin JSON -> the spool event to write (whitelisted fields only), or None.
    `chain` gives the process ids to record for the events that carry them (process_chain)."""
    if not isinstance(obj, dict):
        return None
    name = obj.get("hook_event_name")
    sid = session_id8(obj.get("session_id"))
    if name not in HOOK_EVENTS or sid is None:
        return None
    ev: dict[str, Any] = {"v": SPOOL_VERSION, "ts": now, "event": name, "session": sid}
    if project := project_name(obj.get("cwd")):
        ev["project"] = project
    # Not sent by Claude Code (its sessions are named "Claude" by the companion); other AI
    # tools feeding this hook name themselves ("omp").
    if agent := _token(obj.get("agent"), AGENT_MAX_BYTES):
        ev["agent"] = agent
    if chain is not None and name in PIDS_EVENTS and (pids := chain()):
        ev["pids"] = pids
    if name in ("PermissionRequest", "PostToolUse"):
        if tool := _token(obj.get("tool_name"), TOOL_MAX_BYTES):
            ev["tool"] = tool
    elif name == "Notification":
        nt = obj.get("notification_type")
        if isinstance(nt, str) and 0 < len(nt) <= 32 and all(c.isalnum() or c == "_" for c in nt):
            ev["notification_type"] = nt
    return ev


def status_event(obj: Any, now: float) -> dict[str, Any] | None:
    """A status line's stdin JSON -> a usage spool event, or None when it has no rate limits."""
    if not isinstance(obj, dict):
        return None
    limits = rate_limits(obj.get("rate_limits"))
    if limits is None:
        return None
    ev: dict[str, Any] = {"v": SPOOL_VERSION, "ts": now, "event": STATUS_EVENT, "rate_limits": limits}
    if sid := session_id8(obj.get("session_id")):
        ev["session"] = sid
    if project := project_name(obj.get("cwd")):
        ev["project"] = project
    return ev


# ---- spool ----------------------------------------------------------------
def write_event(event: dict[str, Any], spool: Path | None = None) -> Path | None:
    """Atomically drop one event file into the spool. Does nothing if the spool
    directory doesn't exist (that is the off switch: `claude-setup --remove`)."""
    if spool is None:
        from .paths import claude_spool_dir

        spool = claude_spool_dir()
    if not spool.is_dir():
        return None
    data = json.dumps(event, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    if len(data) > MAX_FILE_BYTES:
        return None
    name = f"{time.time_ns():020d}-{os.urandom(4).hex()}.json"
    tmp = spool / f".{name}.tmp"
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0), 0o600)
    try:
        os.write(fd, data)
    finally:
        os.close(fd)
    final = spool / name
    os.replace(tmp, final)
    if random.randrange(PRUNE_ONE_IN) == 0:
        prune(spool, time.time())
    return final


def prune(spool: Path, now: float, max_age: float = MAX_AGE_S, temp_only: bool = False) -> int:
    """Delete spool files (and stray temp files) older than max_age. Returns how many."""
    removed = 0
    try:
        entries = list(os.scandir(spool))
    except OSError:
        return 0
    for entry in entries:
        if not (entry.name.endswith(".tmp") or (entry.name.endswith(".json") and not temp_only)):
            continue
        try:
            if now - entry.stat(follow_symlinks=False).st_mtime > max_age:
                os.unlink(entry.path)
                removed += 1
        except OSError:
            pass
    return removed


def read_stdin(stream: BinaryIO, limit: int | None = None) -> bytes | None:
    """All of stdin (so Claude Code never sees a broken pipe), or None if over limit."""
    limit = MAX_STDIN_BYTES if limit is None else limit
    chunks, size = [], 0
    while True:
        chunk = stream.read(1 << 20)
        if not chunk:
            break
        size += len(chunk)
        if size <= limit:
            chunks.append(chunk)
    return b"".join(chunks) if size <= limit else None


def _parse(raw: bytes | None) -> Any:
    if not raw:
        return None
    try:
        return json.loads(raw.decode("utf-8", errors="replace"))
    except ValueError:
        return None


# ---- entry points -----------------------------------------------------------
def hook_main(stdin: BinaryIO | None = None, spool: Path | None = None,
              clock=time.time, chain=process_chain) -> int:
    """`bureau claude-hook`: never prints, never fails, always exits 0."""
    try:
        obj = _parse(read_stdin(stdin or sys.stdin.buffer))
        if (ev := hook_event(obj, clock(), chain)) is not None:
            write_event(ev, spool)
    except BaseException:       # noqa: BLE001 - a hook must never get in Claude's way
        pass
    return 0


def default_line(obj: Any) -> str:
    """`Opus 4.5 · 5h 42% · 7d 18%`, with whatever parts are known."""
    name = None
    if isinstance(obj, dict):
        model = obj.get("model")
        if isinstance(model, dict):
            name = _token(model.get("display_name"), 40) or _token(model.get("id"), 40)
        elif isinstance(model, str):
            name = _token(model, 40)
    parts = [name or "Claude"]
    limits = rate_limits(obj.get("rate_limits")) if isinstance(obj, dict) else None
    for window, label in (("five_hour", "5h"), ("seven_day", "7d")):
        if limits and window in limits:
            parts.append(f"{label} {round(limits[window]['pct'])}%")
    return " · ".join(parts)


def git_bash() -> str | None:
    """Git for Windows' bash.exe. Not shutil.which("bash"): on a machine with WSL that can be
    C:\\Windows\\System32\\bash.exe, which Claude Code does not use.

    Not shutil.which("git") either: on Windows it looks in the current directory first, and
    for git.bat / git.cmd too, so a repository with its own git.bat (and bin\\bash.exe) would
    pick the shell that runs `--then`. Only git.exe in an absolute PATH directory counts."""
    import os

    found = []
    for d in os.environ.get("PATH", "").split(os.pathsep):
        d = d.strip().strip('"')
        if d and os.path.isabs(d) and (git := Path(d) / "git.exe").is_file():
            for up in list(git.resolve().parents)[:3]:
                found.append(up / "bin" / "bash.exe")
            break
    found.append(Path(os.environ.get("ProgramFiles", r"C:\Program Files")) / "Git" / "bin" / "bash.exe")
    return next((str(p) for p in found if p.is_file()), None)


def _run_then(command: str, raw: bytes) -> bytes | None:
    """Runs the user's previous status-line command (copied from their own
    settings.json, which Claude Code already runs through a shell) with the
    same stdin, and returns its stdout."""
    import subprocess

    try:
        if sys.platform == "win32":
            # Claude Code runs status lines with Git Bash on Windows when it has one.
            bash = git_bash()
            args: Any = [bash, "-c", command] if bash else command
            shell = bash is None
        else:
            args, shell = command, True
        done = subprocess.run(args, shell=shell, input=raw, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, timeout=10)
        return done.stdout
    except Exception:
        return None


def statusline_main(argv: list[str], stdin: BinaryIO | None = None,
                    stdout: BinaryIO | None = None, spool: Path | None = None,
                    clock=time.time) -> int:
    """`bureau claude-statusline [--then CMD]`: record usage, print a status line."""
    out = stdout or sys.stdout.buffer
    then = None
    for i, arg in enumerate(argv):
        if arg == "--then" and i + 1 < len(argv):
            then = argv[i + 1]
        elif arg.startswith("--then="):
            then = arg[len("--then="):]
    raw: bytes | None = None
    obj = None
    try:
        raw = read_stdin(stdin or sys.stdin.buffer, 1 << 20)
        obj = _parse(raw)
        if (ev := status_event(obj, clock())) is not None:
            write_event(ev, spool)
    except BaseException:       # noqa: BLE001
        pass
    try:
        text = _run_then(then, raw or b"") if then else None
        if text is None:
            text = (default_line(obj) + "\n").encode("utf-8")
        out.write(text)
        out.flush()
    except BaseException:       # noqa: BLE001
        pass
    return 0
