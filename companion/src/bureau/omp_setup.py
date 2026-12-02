"""`bureau omp-setup`: show omp (oh-my-pi) agent sessions on the board's Agents page.

Writes one small omp extension (`bureau.ts` in omp's user extensions folder). On a few
agent events it runs the same `claude-hook` command as Claude Code, with a Claude-shaped
event on stdin plus `"agent": "omp"`, so the board's
Agents page shows omp sessions next to Claude Code's, marked "omp":

    agent starts a turn          -> UserPromptSubmit           -> Working
    the `ask` tool asks you      -> PermissionRequest          -> Has a question
    you answered                 -> PostToolUse                -> Working
    the turn ends                -> Notification(idle_prompt)  -> Waiting for you
    session starts / switches    -> SessionStart
    session closes               -> SessionEnd                 -> gone

An open session is waiting for you between turns, so it stays on the board: every
HEARTBEAT_MIN minutes the extension sends its last state again. That also brings it back
after the companion restarts (the companion keeps sessions in memory only).

Only the main agent counts (subagents and advisors are skipped). What leaves omp is
the event name, a SHA-256 of the session id, the project folder's name and the tool
name; prompts, tool input and replies never do. omp's tool approval prompts have no
extension event, so they are not shown (omp's default approval mode asks for nothing).

Shows what it would write and writes nothing unless given --write.
"""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path

from .claude_setup import hook_launcher, spool_on
from .providers.common.net import refuse_link, safe_atomic_write_text

EXTENSION_FILE = "bureau.ts"
MARK = "Written by `bureau omp-setup`"
HEARTBEAT_MIN = 5   # the companion forgets a session after 30 min without an event

TEMPLATE = """\
// Written by `bureau omp-setup` (Bureau desk display); `bureau omp-setup --remove --write` deletes it.
// Shows this omp session on the board's Claude Code page: working, has a question (the `ask`
// tool), done. Each event runs Bureau's hook with the event name, a SHA-256 of
// the session id, the project folder's name and the tool name. Nothing else leaves omp.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { tmpdir } from "node:os";

const PYTHON = __PYTHON__;
const HOOK_ARGS = __HOOK_ARGS__;

export default function bureau(pi: any) {
\tpi.setLabel?.("Bureau desk display");
\t// The last state sent: sent again every few minutes while the session is open.
\tlet last: [string, string | undefined, string | undefined] | null = null;
\tconst send = (ctx: any, event: string, tool?: string, notification?: string) => {
\t\tif (ctx?.agent?.kind && ctx.agent.kind !== "main") return; // subagents, advisors
\t\tlet id = "";
\t\ttry {
\t\t\tid = String(ctx?.sessionManager?.getSessionId?.() ?? "");
\t\t} catch {}
\t\tif (!id) return;
\t\tconst event_: Record<string, string> = {
\t\t\thook_event_name: event,
\t\t\tsession_id: createHash("sha256").update(id).digest("hex"),
\t\t\tcwd: String(ctx?.cwd ?? ""),
\t\t\tagent: "omp",
\t\t};
\t\tif (tool) event_.tool_name = tool;
\t\tif (notification) event_.notification_type = notification;
\t\tlast = event === "SessionEnd" ? null : event === "SessionStart" && last ? last : [event, tool, notification];
\t\ttry {
\t\t\tconst child = spawn(PYTHON, HOOK_ARGS, {
\t\t\t\tcwd: tmpdir(),
\t\t\t\tstdio: ["pipe", "ignore", "ignore"],
\t\t\t\twindowsHide: true,
\t\t\t});
\t\t\tchild.on("error", () => {});
\t\t\tchild.stdin?.on("error", () => {});
\t\t\tchild.stdin?.end(JSON.stringify(event_));
\t\t\tchild.unref();
\t\t} catch {}
\t};
\tpi.on("session_start", (_e: unknown, ctx: any) => {
\t\tsend(ctx, "SessionStart");
\t\tconst again = () => {
\t\t\tif (last) send(ctx, last[0], last[1], last[2]);
\t\t};
\t\t// Managed by omp: cleared when the session ends, and a throw can't take omp down.
\t\tif (ctx?.setInterval) ctx.setInterval(again, __HEARTBEAT_MS__);
\t});
\tpi.on("session_switch", (_e: unknown, ctx: any) => {
\t\tlast = null; // another session: nothing of the old one's state carries over
\t\tsend(ctx, "SessionStart");
\t});
\tpi.on("agent_start", (_e: unknown, ctx: any) => send(ctx, "UserPromptSubmit"));
\tpi.on("tool_call", (e: any, ctx: any) => {
\t\tif (e?.toolName === "ask") send(ctx, "PermissionRequest", "AskUserQuestion");
\t});
\tpi.on("tool_result", (e: any, ctx: any) => {
\t\tif (e?.toolName === "ask") send(ctx, "PostToolUse", "ask");
\t});
\t// The turn is over: the session waits for you (and stays on the board) until the next prompt.
\tpi.on("agent_end", (_e: unknown, ctx: any) => send(ctx, "Notification", undefined, "idle_prompt"));
\tpi.on("session_shutdown", (_e: unknown, ctx: any) => send(ctx, "SessionEnd"));
}
"""


def extensions_dir() -> Path:
    """omp's user extensions folder (PI_CODING_AGENT_DIR moves the agent folder)."""
    agent = os.environ.get("PI_CODING_AGENT_DIR")
    return (Path(agent).expanduser() if agent else Path.home() / ".omp" / "agent") / "extensions"


def extension_source(python: str | None = None) -> str:
    """The extension, with this interpreter (run without a shell, so no quoting)."""
    exe, args = hook_launcher(python)
    return (TEMPLATE.replace("__HOOK_ARGS__", json.dumps([*args, "claude-hook"]))
            .replace("__HEARTBEAT_MS__", str(HEARTBEAT_MIN * 60_000))
            .replace("__PYTHON__", json.dumps(exe)))


def main(write: bool = False, undo: bool = False, directory: Path | None = None,
         spool: Path | None = None) -> int:
    from .paths import claude_spool_dir

    path = (directory or extensions_dir()) / EXTENSION_FILE
    print(f"omp extension: {path}")
    try:
        refuse_link(path)
        existing = path.read_text(encoding="utf-8", errors="replace") if path.is_file() else ""
    except OSError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    ours = existing.startswith(f"// {MARK} ")
    if path.exists() and not ours:
        print("error: that file isn't Bureau's; move it away first", file=sys.stderr)
        return 1
    if undo:
        if not ours:
            print("  not installed")
            return 0
        if not write:
            print("\nNothing removed. Run `bureau omp-setup --remove --write` to delete it.")
            return 0
        path.unlink()
        print("  removed (new omp sessions no longer report to the board)")
        return 0

    source = extension_source()
    current = ours and existing == source
    if not write:
        print("  already installed" if current else "  would write the extension (run `bureau omp-setup --write`)")
        print("\nThe board shows omp sessions on its Claude Code page, so Bureau's config.toml needs:\n\n"
              "[claude]\nenabled = true")
        return 0
    try:
        spool_on(spool or claude_spool_dir())
        if current:
            print("  already installed")
            return 0
        path.parent.mkdir(parents=True, exist_ok=True)
        safe_atomic_write_text(path, source)
    except OSError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    print("  written. New omp sessions report to the board (restart running ones).")
    return 0
