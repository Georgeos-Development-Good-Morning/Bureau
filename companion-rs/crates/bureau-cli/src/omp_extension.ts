// Written by `bureau omp-setup` (Bureau desk display); `bureau omp-setup --remove --write` deletes it.
// Shows this omp session on the board's Claude Code page: working, has a question (the `ask`
// tool), done. Each event runs Bureau's hook with the event name, a SHA-256 of
// the session id, the project folder's name and the tool name. Nothing else leaves omp.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { tmpdir } from "node:os";

const PROGRAM = __PROGRAM__;
const HOOK_ARGS = __HOOK_ARGS__;

export default function bureau(pi: any) {
	pi.setLabel?.("Bureau desk display");
	// The last state sent: sent again every few minutes while the session is open.
	let last: [string, string | undefined, string | undefined] | null = null;
	const send = (ctx: any, event: string, tool?: string, notification?: string) => {
		if (ctx?.agent?.kind && ctx.agent.kind !== "main") return; // subagents, advisors
		let id = "";
		try {
			id = String(ctx?.sessionManager?.getSessionId?.() ?? "");
		} catch {}
		if (!id) return;
		const event_: Record<string, string> = {
			hook_event_name: event,
			session_id: createHash("sha256").update(id).digest("hex"),
			cwd: String(ctx?.cwd ?? ""),
			agent: "omp",
		};
		if (tool) event_.tool_name = tool;
		if (notification) event_.notification_type = notification;
		last = event === "SessionEnd" ? null : event === "SessionStart" && last ? last : [event, tool, notification];
		try {
			const child = spawn(PROGRAM, HOOK_ARGS, {
				cwd: tmpdir(),
				stdio: ["pipe", "ignore", "ignore"],
				windowsHide: true,
			});
			child.on("error", () => {});
			child.stdin?.on("error", () => {});
			child.stdin?.end(JSON.stringify(event_));
			child.unref();
		} catch {}
	};
	pi.on("session_start", (_e: unknown, ctx: any) => {
		send(ctx, "SessionStart");
		const again = () => {
			if (last) send(ctx, last[0], last[1], last[2]);
		};
		// Managed by omp: cleared when the session ends, and a throw can't take omp down.
		if (ctx?.setInterval) ctx.setInterval(again, __HEARTBEAT_MS__);
	});
	pi.on("session_switch", (_e: unknown, ctx: any) => {
		last = null; // another session: nothing of the old one's state carries over
		send(ctx, "SessionStart");
	});
	pi.on("agent_start", (_e: unknown, ctx: any) => send(ctx, "UserPromptSubmit"));
	pi.on("tool_call", (e: any, ctx: any) => {
		if (e?.toolName === "ask") send(ctx, "PermissionRequest", "AskUserQuestion");
	});
	pi.on("tool_result", (e: any, ctx: any) => {
		if (e?.toolName === "ask") send(ctx, "PostToolUse", "ask");
	});
	// The turn is over: the session waits for you (and stays on the board) until the next prompt.
	pi.on("agent_end", (_e: unknown, ctx: any) => send(ctx, "Notification", undefined, "idle_prompt"));
	pi.on("session_shutdown", (_e: unknown, ctx: any) => send(ctx, "SessionEnd"));
}
