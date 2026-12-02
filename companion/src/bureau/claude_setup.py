"""`bureau claude-setup`: add (or remove) Bureau's hooks and status line in
Claude Code's settings.json.

Shows what it would change and writes nothing unless given --write. Existing
hooks are kept (ours is appended next to them); an existing status line is kept
by wrapping it (`bureau claude-statusline --then "<your command>"`), and
`--remove` puts it back. A backup of settings.json is made before every write.
"""

from __future__ import annotations

import copy
import json
import os
import re
import shlex
import shutil
import stat
import sys
import time
from pathlib import Path
from typing import Any

from .providers.common.net import refuse_link, safe_atomic_write_text

HOOK_MARK = "bureau claude-hook"
WINDOWS_PLAIN_PATH = re.compile(r"[A-Za-z0-9_./:-]+")
STATUS_MARK = "bureau claude-statusline"
EVENTS = ("SessionStart", "SessionEnd", "UserPromptSubmit", "PermissionRequest",
          "PostToolUse", "Notification", "Stop")
HOOK_TIMEOUT_S = 5


class SetupError(RuntimeError):
    pass


def settings_path() -> Path:
    base = os.environ.get("CLAUDE_CONFIG_DIR")
    return (Path(base) if base else Path.home() / ".claude") / "settings.json"


def python_command(executable: str | None = None, windows: bool | None = None) -> str:
    """The current interpreter, quoted for the shell Claude Code uses (sh -c, or
    Git Bash on Windows), so the hooks work without bureau on PATH."""
    exe = executable or sys.executable
    if windows if windows is not None else sys.platform == "win32":
        path = exe.replace("\\", "/")
        # Claude Code runs hooks with Git Bash, or PowerShell when Git Bash is missing. No quoted
        # form works in both (PowerShell needs `& "..."`, which bash rejects), but a plain
        # forward-slash path does, so leave it unquoted whenever that is safe.
        if WINDOWS_PLAIN_PATH.fullmatch(path):
            return path
        quoted = shlex.quote(path)
        return f"'{path}'" if quoted == path else quoted
    return shlex.quote(exe)


def windows_needs_git_bash(command: str) -> bool:
    """True when a generated Windows command is quoted and so only runs under Git Bash."""
    return command.startswith(("'", '"'))


def hook_launcher(executable: str | None = None) -> tuple[str, list[str]]:
    exe = executable or sys.executable
    if getattr(sys, "frozen", False):
        if executable is None and sys.platform == "win32":
            exe = str(Path(exe).with_name("bureau-cli.exe"))
        return exe, []
    return exe, ["-P", "-m", "bureau"]


def commands(executable: str | None = None, windows: bool | None = None) -> tuple[str, str]:
    exe, args = hook_launcher(executable)
    prefix = " ".join([python_command(exe, windows), *args])
    return f"{prefix} claude-hook", f"{prefix} claude-statusline"


def snippet(hook_cmd: str, status_cmd: str) -> dict[str, Any]:
    return {
        "hooks": {ev: [{"hooks": [{"type": "command", "command": hook_cmd, "timeout": HOOK_TIMEOUT_S}]}]
                  for ev in EVENTS},
        "statusLine": {"type": "command", "command": status_cmd},
    }


def _is_ours(handler: Any, mark: str) -> bool:
    if not isinstance(handler, dict) or handler.get("type", "command") != "command":
        return False
    command = handler.get("command")
    if not isinstance(command, str):
        return False
    try:
        lexer = shlex.shlex(command, posix=True, punctuation_chars=True)
        lexer.whitespace_split = True
        lexer.commenters = ""
        parts = list(lexer)
    except ValueError:
        return False
    if not parts:
        return False
    exe = parts[0].rsplit("/", 1)[-1].lower().removesuffix(".exe")
    args = parts[1:]
    if re.fullmatch(r"pythonw?(?:\d+(?:\.\d+)?)?", exe) or exe in ("bureau-cli", "bureau"):
        # Older frozen installs also emitted -m bureau.
        if args[:1] in (["-P"], ["-I"]):
            args = args[1:]
        if args[:2] == ["-m", "bureau"]:
            args = args[2:]
        elif exe not in ("bureau-cli", "bureau"):
            return False
    else:
        return False
    action = mark.split()[-1]
    if args == [action]:
        return True
    if mark != STATUS_MARK or args[:1] != [action]:
        return False
    return (len(args) == 3 and args[1] == "--then") or (len(args) == 2 and args[1].startswith("--then="))


def _then_of(command: str) -> str | None:
    """The wrapped command in `... claude-statusline --then '<cmd>'`, if any."""
    try:
        parts = shlex.split(command)
    except ValueError:
        return None
    for i, part in enumerate(parts):
        if part == "--then" and i + 1 < len(parts):
            return parts[i + 1]
        if part.startswith("--then="):
            return part.removeprefix("--then=")
    return None


def _has_ours(groups: Any) -> bool:
    return isinstance(groups, list) and any(
        _is_ours(h, HOOK_MARK)
        for g in groups if isinstance(g, dict) and isinstance(g.get("hooks"), list)
        for h in g["hooks"])


def _groups(hooks: dict, event: str) -> list:
    groups = hooks.get(event, [])
    if not isinstance(groups, list):
        raise SetupError(f'"hooks.{event}" in settings.json is not a list; not touching it')
    return groups


def merge(settings: dict[str, Any], hook_cmd: str, status_cmd: str) -> tuple[dict[str, Any], list[str]]:
    """settings + our hooks and status line. Idempotent; never drops anything of the user's."""
    if not isinstance(settings, dict):
        raise SetupError("settings.json is not a JSON object")
    out = copy.deepcopy(settings)
    notes: list[str] = []
    hooks = out.setdefault("hooks", {})
    if not isinstance(hooks, dict):
        raise SetupError('"hooks" in settings.json is not an object; not touching it')
    added, updated = [], []
    for event in EVENTS:
        groups = _groups(hooks, event)
        if _has_ours(groups):
            # Already installed: refresh the command if the interpreter moved (new venv path).
            for g in groups:
                for h in g.get("hooks", []) if isinstance(g, dict) and isinstance(g.get("hooks"), list) else []:
                    if _is_ours(h, HOOK_MARK) and h.get("command") != hook_cmd:
                        h["command"] = hook_cmd
                        if event not in updated:
                            updated.append(event)
            continue
        groups.append({"hooks": [{"type": "command", "command": hook_cmd, "timeout": HOOK_TIMEOUT_S}]})
        hooks[event] = groups
        added.append(event)
    if added:
        notes.append(f"hooks: added for {', '.join(added)}")
    if updated:
        notes.append(f"hooks: updated the command for {', '.join(updated)} (the Python path changed)")
    if not added and not updated:
        notes.append("hooks: already installed")

    current = out.get("statusLine")
    if current is None:
        out["statusLine"] = {"type": "command", "command": status_cmd}
        notes.append("status line: added (shows the model and your plan usage)")
    elif _is_ours(current, STATUS_MARK):
        then = _then_of(current.get("command", ""))
        want = status_cmd if then is None else f"{status_cmd} --then {shlex.quote(then)}"
        if current.get("command") != want:
            out["statusLine"] = dict(current, command=want)
            notes.append("status line: updated the command (the Python path changed)")
        else:
            notes.append("status line: already installed")
    elif isinstance(current, dict) and current.get("type") == "command" and isinstance(current.get("command"), str):
        wrapped = dict(current)
        wrapped["command"] = f"{status_cmd} --then {shlex.quote(current['command'])}"
        out["statusLine"] = wrapped
        notes.append("status line: you already have one; it is kept and still shows, Bureau only "
                     "reads the usage numbers on the way (wrapped with --then)")
    else:
        notes.append("status line: left alone (not a command status line); usage won't be shown")
    return out, notes


def remove(settings: dict[str, Any]) -> tuple[dict[str, Any], list[str]]:
    """settings without our hooks; the status line we wrapped is put back."""
    if not isinstance(settings, dict):
        raise SetupError("settings.json is not a JSON object")
    out = copy.deepcopy(settings)
    notes: list[str] = []
    hooks = out.get("hooks")
    removed = 0
    if isinstance(hooks, dict):
        for event in list(hooks):
            groups = hooks[event]
            if not isinstance(groups, list):
                continue
            kept_groups = []
            for g in groups:
                if isinstance(g, dict) and isinstance(g.get("hooks"), list):
                    kept = [h for h in g["hooks"] if not _is_ours(h, HOOK_MARK)]
                    removed += len(g["hooks"]) - len(kept)
                    if not kept:
                        continue
                    g["hooks"] = kept
                kept_groups.append(g)
            if kept_groups:
                hooks[event] = kept_groups
            else:
                del hooks[event]
        if not hooks:
            del out["hooks"]
    notes.append(f"hooks: removed {removed}" if removed else "hooks: none of ours found")

    current = out.get("statusLine")
    if _is_ours(current, STATUS_MARK):
        previous = _then_of(current["command"])
        if previous:
            restored = dict(current)
            restored["command"] = previous
            out["statusLine"] = restored
            notes.append("status line: your previous one is back")
        else:
            del out["statusLine"]
            notes.append("status line: removed")
    return out, notes


def status(path: Path | None = None) -> dict[str, Any]:
    """Read-only check for `bureau doctor`: which of our hooks are installed."""
    path = path or settings_path()
    try:
        settings = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {"settings": "not found", "hooks": [], "statusline": "none"}
    except (OSError, ValueError) as e:
        return {"settings": f"unreadable ({type(e).__name__})", "hooks": [], "statusline": "none"}
    hooks = settings.get("hooks") if isinstance(settings, dict) else None
    installed = []
    if isinstance(hooks, dict):
        for event in EVENTS:
            if _has_ours(hooks.get(event)):
                installed.append(event)
    sl = settings.get("statusLine") if isinstance(settings, dict) else None
    if _is_ours(sl, STATUS_MARK):
        line = "bureau (wrapping yours)" if _then_of(sl["command"]) else "bureau"
    else:
        line = "none" if sl is None else "someone else's (usage not collected)"
    return {"settings": "found", "hooks": installed, "statusline": line}


def _write_json(path: Path, data: dict[str, Any]) -> None:
    # Write through a symlinked settings.json to the real file, and make the temp file in
    # the real directory, owner-only from the start (settings.json can hold env secrets).
    path = Path(os.path.realpath(path))
    path.parent.mkdir(parents=True, exist_ok=True)
    text = json.dumps(data, indent=2, ensure_ascii=False) + "\n"
    mode = stat.S_IMODE(path.stat().st_mode) if path.exists() else 0o600
    safe_atomic_write_text(path, text, mode)


def spool_on(spool: Path) -> None:
    """Creates the private spool folder: hooks (Claude Code's and omp's) write only into an existing one."""
    from .claude_hook import DISABLED_MARKER

    refuse_link(spool)
    spool.mkdir(parents=True, exist_ok=True, mode=0o700)
    refuse_link(spool)
    if os.name == "posix":
        spool.chmod(0o700)
    marker = spool / DISABLED_MARKER
    refuse_link(marker)
    marker.unlink(missing_ok=True)


def _spool_off(spool: Path) -> None:
    from .claude_hook import DISABLED_MARKER, spool_file

    refuse_link(spool)
    if not spool.is_dir():
        return
    for f in spool.iterdir():
        if (spool_file(f.name) or f.name == DISABLED_MARKER) and not f.is_symlink() and f.is_file():
            try:
                refuse_link(f)
                f.unlink(missing_ok=True)
            except OSError:
                continue
    try:
        spool.rmdir()
    except OSError:
        # Unrelated files prevented removing the folder; mark it disabled so hooks stop writing.
        safe_atomic_write_text(spool / DISABLED_MARKER, "disabled\n")


def main(write: bool = False, undo: bool = False, path: Path | None = None,
         spool: Path | None = None, clock=time.time) -> int:
    from .paths import claude_spool_dir

    path = path or settings_path()
    spool = spool or claude_spool_dir()
    try:
        settings: dict[str, Any] = {}
        if path.exists():
            try:
                settings = json.loads(path.read_text(encoding="utf-8"))
            except ValueError as e:
                raise SetupError(f"{path} is not valid JSON ({e}); fix it first") from e
        hook_cmd, status_cmd = commands()
        new, notes = remove(settings) if undo else merge(settings, hook_cmd, status_cmd)
    except SetupError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1

    print(f"Claude Code settings: {path}")
    for n in notes:
        print(f"  {n}")
    if sys.platform == "win32" and not undo and windows_needs_git_bash(hook_cmd):
        print("  note: Python's path has characters that need quoting, so these hooks only run "
              "where Claude Code uses Git Bash (not PowerShell). Installing Git for Windows fixes it.")
    if not write:
        if undo:
            print("\nNothing written. Run `bureau claude-setup --remove --write` to apply.")
        else:
            print("\nMerge this into your settings.json (or run `bureau claude-setup --write`):\n")
            print(json.dumps(snippet(hook_cmd, status_cmd), indent=2, ensure_ascii=False))
            print("\nThen turn it on in Bureau's config.toml:\n\n[claude]\nenabled = true")
        return 0

    try:
        refuse_link(spool)
        if new != settings:
            if path.exists():
                print(f"  backup: {_backup(path, clock())}")
            _write_json(path, new)
            print("  settings.json updated")
        else:
            print("  settings.json already up to date")
        if undo:
            _spool_off(spool)
        else:
            spool_on(spool)
    except OSError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    if not undo:
        print("\nNew Claude Code sessions pick this up. Turn it on in Bureau's config.toml:"
              "\n\n[claude]\nenabled = true")
    return 0


def _backup(path: Path, now: float) -> Path:
    stamp = time.strftime("%Y%m%d-%H%M%S", time.localtime(now))
    base = f"{path.name}.bureau-backup-{stamp}"
    n = 0
    with path.open("rb") as src:
        while True:
            backup = path.with_name(f"{base}-{n}" if n else base)
            try:
                flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0)
                fd = os.open(backup, flags, 0o600)
            except FileExistsError:
                n += 1
                continue
            try:
                with os.fdopen(fd, "wb") as dst:
                    shutil.copyfileobj(src, dst)
            except BaseException:
                backup.unlink(missing_ok=True)
                raise
            return backup
