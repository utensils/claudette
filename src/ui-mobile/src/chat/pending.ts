import { arr, asRecord, str, type Json } from "../client/decode";
import type { AgentQuestion, ChatSnapshot, QuestionOption } from "../client";

// What an agent is waiting on, read from `get_chat_snapshot`'s
// `pending_controls` or an `agent-permission-prompt` event. The tool input is
// the agent's own (`multiSelect`, `plan`), not the Inbox feed's wire shape.

export interface PendingControl {
  toolUseId: string;
  toolName: string;
  kind: "question" | "plan" | "permission";
  input: Json;
}

function kindOf(toolName: string, kind: string | null): PendingControl["kind"] {
  if (kind === "ask_user_question" || toolName === "AskUserQuestion") return "question";
  if (kind === "exit_plan_mode" || toolName === "ExitPlanMode") return "plan";
  return "permission";
}

export function pendingFromSnapshot(snapshot: Pick<ChatSnapshot, "pending_controls">): PendingControl[] {
  const out: PendingControl[] = [];
  for (const raw of snapshot.pending_controls ?? []) {
    const c = asRecord(raw);
    const toolUseId = c && str(c, "tool_use_id");
    const toolName = c && str(c, "tool_name");
    if (!c || !toolUseId || toolName === null) continue;
    out.push({ toolUseId, toolName, kind: kindOf(toolName, str(c, "kind")), input: asRecord(c.input) ?? {} });
  }
  return out;
}

/** An `agent-permission-prompt` event's payload, or `null` if it is not one. */
export function pendingFromPrompt(payload: unknown): { chatSessionId: string; control: PendingControl } | null {
  const p = asRecord(payload);
  const chatSessionId = p && str(p, "chat_session_id");
  const toolUseId = p && str(p, "tool_use_id");
  const toolName = p && str(p, "tool_name");
  if (!p || !chatSessionId || !toolUseId || toolName === null) return null;
  return { chatSessionId, control: { toolUseId, toolName, kind: kindOf(toolName, null), input: asRecord(p.input) ?? {} } };
}

export function questionsOf(input: Json): AgentQuestion[] {
  const out: AgentQuestion[] = [];
  for (const raw of arr(input, "questions")) {
    const q = asRecord(raw);
    const question = q && str(q, "question");
    if (!q || !question) continue;
    const options: QuestionOption[] = [];
    for (const o of arr(q, "options")) {
      const opt = asRecord(o);
      const label = opt && str(opt, "label");
      if (opt && label) options.push({ label, description: str(opt, "description") });
    }
    out.push({
      question,
      header: str(q, "header"),
      options,
      multiSelect: q.multiSelect === true || q.multi_select === true,
      optional: q.optional === true,
    });
  }
  return out;
}

/**
 * The ACP permission option "Allow once" sends, or `null`. As on the desktop's
 * approval card, the option id goes only when the host offers both allow-once
 * and allow-always; otherwise Approve sends no id and the host picks.
 */
export function allowOnceOptionId(input: Json): string | null {
  const options = arr(input, "acpOptions").flatMap((raw) => {
    const o = asRecord(raw);
    const optionId = o && str(o, "optionId")?.trim();
    const kind = o && str(o, "kind")?.trim();
    return optionId && kind ? [{ optionId, kind }] : [];
  });
  const once = options.find((o) => o.kind === "allow_once");
  return once && options.some((o) => o.kind === "allow_always") ? once.optionId : null;
}

export function planOf(input: Json): string {
  return str(input, "plan") ?? "";
}

/** What a tool call runs or touches, for its line in the chat. A search names its pattern, not the folder it looks in. */
export function targetOf(input: Json, toolName?: string | null): string | null {
  const keys =
    toolName === "Grep" || toolName === "Glob"
      ? ["pattern", "command", "file_path", "path", "url"]
      : ["command", "file_path", "path", "url", "pattern"];
  for (const key of keys) {
    const v = str(input, key);
    if (v) return v;
  }
  return null;
}

/** The tool names of Codex's approval requests, which ACP agents' requests use too. */
const CODEX_APPROVAL_TOOLS = new Set(["CodexCommandApproval", "CodexFileChangeApproval", "CodexPermissionsApproval"]);

/**
 * What a permission prompt asks the user to approve, uncut. The same rule as
 * the host's Inbox feed (`permission_request` in `src/ops/inbox`): decided by
 * the tool's name, never by keys of the input, which the agent chooses.
 */
export function requestOf(toolName: string, input: Json): string | null {
  if (toolName === "Bash") return str(input, "command");
  const { subagent_run_id: _host, ...rest } = input;
  let shown: Json = rest;
  if (CODEX_APPROVAL_TOOLS.has(toolName)) {
    const target = targetOf(input);
    const warning = str(input, "securityWarning");
    if (target) return warning ? `${target}\n\n${warning}` : target;
    shown = Object.fromEntries(Object.entries(rest).filter(([key]) => !/^(acp|codex)/.test(key)));
  }
  return Object.keys(shown).length > 0 ? JSON.stringify(shown, null, 2) : null;
}
