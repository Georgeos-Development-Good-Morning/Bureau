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
import re
import stat
import sys
import time
from itertools import islice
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
MAX_SPOOL_SCAN = 4096
MAX_OUTPUT_BYTES = 1 << 20
_SPOOL_NAME = re.compile(r"[0-9]{20}-[0-9a-f]{8}\.json")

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
    try:
        value = float(value)
    except OverflowError:
        return None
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
    if not isinstance(name, str) or name not in HOOK_EVENTS or sid is None:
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
        if sys.platform == "win32" and chain is process_chain:
            from .window_focus import process_creation_time

            # A parent must already have existed when its child was created.
            # A newer process with that PID means the original parent exited.
            child = process_creation_time(os.getpid())
            times = {}
            for pid in pids:
                created = process_creation_time(pid)
                if child is None or created is None or created > child:
                    break
                times[str(pid)] = child = created
            ev["pid_times"] = times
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
DISABLED_MARKER = ".disabled"


def spool_file(name: str) -> bool:
    if name.startswith(".") and name.endswith(".tmp"):
        name = name[1:-4]
    return _SPOOL_NAME.fullmatch(name) is not None


def write_event(event: dict[str, Any], spool: Path | None = None) -> Path | None:
    """Atomically drop one event file into the spool. Does nothing if the spool
    directory doesn't exist or carries a disabled marker (`claude-setup --remove`)."""
    if spool is None:
        from .paths import claude_spool_dir

        spool = claude_spool_dir()
    from .providers.common.net import refuse_link

    refuse_link(spool)
    if not spool.is_dir():
        return None
    marker = spool / DISABLED_MARKER
    refuse_link(marker)
    if marker.exists():
        return None
    data = json.dumps(event, separators=(",", ":"), ensure_ascii=False, allow_nan=False).encode("utf-8")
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
    from .providers.common.net import is_link, refuse_link

    try:
        refuse_link(spool)
        with os.scandir(spool) as entries:
            for entry in islice(entries, MAX_SPOOL_SCAN):
                if not (entry.name.endswith(".json.tmp") or (entry.name.endswith(".json") and not temp_only)):
                    continue
                try:
                    info = entry.stat(follow_symlinks=False)
                    if stat.S_ISREG(info.st_mode) and not is_link(info) and now - info.st_mtime > max_age:
                        os.unlink(entry.path)
                        removed += 1
                except OSError:
                    pass
    except OSError:
        pass
    return removed


def _win32_job_for(proc_handle: int):
    """Create a kill-on-close Windows Job Object and assign `proc_handle` to it."""
    import ctypes as c
    from ctypes import wintypes as w

    class _IoCounters(c.Structure):
        _fields_ = [(n, c.c_uint64) for n in (
            "ReadOperationCount", "WriteOperationCount", "OtherOperationCount",
            "ReadTransferCount", "WriteTransferCount", "OtherTransferCount",
        )]

    class _BasicLimit(c.Structure):
        _fields_ = [
            ("PerProcessUserTimeLimit", c.c_int64),
            ("PerJobUserTimeLimit", c.c_int64),
            ("LimitFlags", w.DWORD),
            ("MinimumWorkingSetSize", c.c_size_t),
            ("MaximumWorkingSetSize", c.c_size_t),
            ("ActiveProcessLimit", w.DWORD),
            ("Affinity", c.c_size_t),
            ("PriorityClass", w.DWORD),
            ("SchedulingClass", w.DWORD),
        ]

    class _ExtendedLimit(c.Structure):
        _fields_ = [
            ("BasicLimitInformation", _BasicLimit),
            ("IoInfo", _IoCounters),
            ("ProcessMemoryLimit", c.c_size_t),
            ("JobMemoryLimit", c.c_size_t),
            ("PeakProcessMemoryUsed", c.c_size_t),
            ("PeakJobMemoryUsed", c.c_size_t),
        ]

    k32 = c.WinDLL("kernel32.dll", winmode=0x800, use_last_error=True)
    k32.CreateJobObjectW.argtypes, k32.CreateJobObjectW.restype = [c.c_void_p, w.LPCWSTR], w.HANDLE
    k32.SetInformationJobObject.argtypes, k32.SetInformationJobObject.restype = [
        w.HANDLE, c.c_int, c.c_void_p, w.DWORD,
    ], w.BOOL
    k32.AssignProcessToJobObject.argtypes, k32.AssignProcessToJobObject.restype = [w.HANDLE, w.HANDLE], w.BOOL
    k32.TerminateJobObject.argtypes, k32.TerminateJobObject.restype = [w.HANDLE, w.UINT], w.BOOL
    k32.CloseHandle.argtypes, k32.CloseHandle.restype = [w.HANDLE], w.BOOL

    job = k32.CreateJobObjectW(None, None)
    if not job:
        return None
    info = _ExtendedLimit()
    info.BasicLimitInformation.LimitFlags = 0x2000  # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    if not k32.SetInformationJobObject(job, 9, c.byref(info), c.sizeof(info)) or not k32.AssignProcessToJobObject(
        job, w.HANDLE(proc_handle)
    ):
        k32.CloseHandle(job)
        return None
    return k32, job


def bounded_stdout(args: Any, *, timeout: float, max_bytes: int, input_data: bytes | None = None,
                   shell: bool = False, creationflags: int = 0) -> tuple[int, bytes]:
    """Read through EOF with a byte and time limit, terminating the process tree on failure."""
    import queue
    import signal
    import subprocess
    import tempfile
    import threading
    from contextlib import nullcontext

    result: queue.SimpleQueue[bytes | Exception] = queue.SimpleQueue()

    def read_stdout(stream: BinaryIO) -> None:
        try:
            output = bytearray()
            while len(output) <= max_bytes:
                chunk = stream.read(min(65536, max_bytes + 1 - len(output)))
                if not chunk:
                    result.put(bytes(output))
                    return
                output += chunk
            result.put(ValueError("subprocess output exceeded the byte limit"))
        except Exception as e:
            result.put(e)

    deadline = time.monotonic() + timeout
    source = tempfile.TemporaryFile() if input_data is not None else nullcontext(subprocess.DEVNULL)
    popen_kw: dict[str, Any] = {}
    if os.name == "posix":
        popen_kw["start_new_session"] = True
    with source as stdin:
        if input_data is not None:
            stdin.write(input_data)
            stdin.seek(0)
        with subprocess.Popen(args, stdin=stdin, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              shell=shell, creationflags=creationflags, bufsize=0, **popen_kw) as proc:
            assert proc.stdout is not None
            win_job = _win32_job_for(int(proc._handle)) if sys.platform == "win32" else None
            reader = threading.Thread(target=read_stdout, args=(proc.stdout,), daemon=True)
            completed = False
            try:
                reader.start()
                try:
                    output = result.get(timeout=max(0, deadline - time.monotonic()))
                except queue.Empty:
                    raise subprocess.TimeoutExpired(args, timeout) from None
                if isinstance(output, Exception):
                    raise output
                rc = proc.wait(timeout=max(0, deadline - time.monotonic()))
                completed = True
                return rc, output
            finally:
                if not completed:
                    if win_job is not None:
                        k32, job = win_job
                        k32.TerminateJobObject(job, 1)
                    elif os.name == "posix":
                        try:
                            os.killpg(proc.pid, signal.SIGKILL)
                        except (ProcessLookupError, PermissionError):
                            pass
                    if proc.poll() is None:
                        try:
                            proc.kill()
                        except ProcessLookupError:
                            pass
                    try:
                        proc.wait(timeout=2)
                    except subprocess.TimeoutExpired:
                        pass
                if win_job is not None:
                    k32, job = win_job
                    k32.CloseHandle(job)
                if reader.is_alive():
                    reader.join(timeout=1.0)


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
    try:
        if sys.platform == "win32":
            # Claude Code runs status lines with Git Bash on Windows when it has one.
            bash = git_bash()
            args: Any = [bash, "-c", command] if bash else command
            shell = bash is None
        else:
            args, shell = command, True
        _, output = bounded_stdout(args, shell=shell, input_data=raw, timeout=10, max_bytes=MAX_OUTPUT_BYTES)
        return output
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
