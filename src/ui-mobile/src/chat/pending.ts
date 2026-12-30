import { arr, asRecord, str, type Json } from "../client/decode";
import type { AgentQuestion, ChatSnapshot, QuestionOption } from "../client";
import { optionRef } from "../client/provisional";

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
  // Only the host adds an option's id and kind; another agent's input could only imitate them.
  const permission = str(input, "acpMethod") !== null;
  for (const raw of arr(input, "questions")) {
    const q = asRecord(raw);
    const question = q && str(q, "question");
    if (!q || !question) continue;
    const options: QuestionOption[] = [];
    for (const o of arr(q, "options")) {
      const opt = asRecord(o);
      const label = opt && str(opt, "label");
      if (opt && label) options.push({ label, description: str(opt, "description"), ...(permission ? optionRef(str(opt, "optionId"), str(opt, "kind")) : {}) });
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

/** One of an ACP agent's permission options, id and name as it sent them. The kind is empty when it gave none. */
export interface AcpOption {
  optionId: string;
  kind: string;
  name: string | null;
}

/** `null` when no ACP agent asks. */
export function acpOptionsOf(input: Json): AcpOption[] | null {
  if (str(input, "acpMethod") === null && !Array.isArray(input.acpOptions)) return null;
  return arr(input, "acpOptions").flatMap((raw) => {
    const o = asRecord(raw);
    const optionId = o && str(o, "optionId");
    return o && optionId?.trim() ? [{ optionId, kind: str(o, "kind") ?? "", name: str(o, "name") }] : [];
  });
}

/** The kind as the host compares it, whatever case the agent writes it in. */
const kindOfOption = (o: AcpOption): string => o.kind.trim().toLowerCase();
const isReject = (o: AcpOption): boolean => ["reject_once", "reject_always"].includes(kindOfOption(o));

/**
 * The permission option "Allow once" sends, or `null`. No id goes when the only
 * option that allows is a plainly written allow-once, which every host picks by
 * itself. In any other mix a host before D103 could pick a lasting one.
 */
export function allowOnceOptionId(options: AcpOption[] | null): string | null {
  const once = options?.find((o) => kindOfOption(o) === "allow_once");
  if (!options || !once) return null;
  return once.kind.trim() !== "allow_once" || options.some((o) => o !== once && !isReject(o)) ? once.optionId : null;
}

/**
 * The options to offer by name in place of "Allow once", because the agent has
 * nothing that allows the request just once (the host refuses a plain approval
 * then, D103). `null` when "Allow once" is right, also for an agent that has no
 * such options (`null`). Empty when it can only be denied.
 */
export function lastingOptions(options: AcpOption[] | null): AcpOption[] | null {
  if (!options || options.some((o) => kindOfOption(o) === "allow_once")) return null;
  return options.filter((o) => !isReject(o));
}

/** Whether the option is known to allow every later request like this one. */
export const isAlways = (o: AcpOption): boolean => kindOfOption(o) === "allow_always";

/** A question's option that can cover later requests too, as an `AcpOption`. `null` for any other. */
export function lastingChoice(o: QuestionOption): AcpOption | null {
  if (o.optionId === undefined) return null;
  const option = { optionId: o.optionId, kind: o.kind ?? "", name: o.label };
  return kindOfOption(option) === "allow_once" || isReject(option) ? null : option;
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
