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
    });
  }
  return out;
}

export function planOf(input: Json): string {
  return str(input, "plan") ?? "";
}

/** What a permission prompt wants to run or touch, for its card. A search names its pattern, not the folder it looks in. */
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
