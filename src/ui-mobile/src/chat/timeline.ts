import { arr, asRecord, num, str, type Json } from "../client/decode";
import type { ChatSnapshot } from "../client";
import { targetOf } from "./pending";
import { AGENT_TOOLS, type LiveTool } from "./stream";

// The chat as one list: messages, each tool call as one line after the
// message it followed, and subagents collapsed into one card. Positions follow
// the desktop (`MessagesWithTurns`): a turn's checkpoint names its last
// message, and an activity's ordinal says after which assistant message of
// the turn it ran (0 is right after the user's message).

export interface Subagent {
  id: string;
  description: string | null;
  model: string | null;
  running: boolean;
  /** Ended badly: failed, stopped or killed. */
  failed: boolean;
  lastTool: string | null;
  lastTarget: string | null;
}

export type TimelineItem =
  | { kind: "message"; id: string; role: "user" | "assistant" | "system"; text: string }
  | { kind: "tool"; id: string; name: string; target: string | null }
  | { kind: "agents"; id: string; agents: Subagent[] };

interface Activity {
  id: string;
  ordinal: number;
  item: { kind: "tool"; name: string; target: string | null } | { kind: "agent"; agent: Subagent };
}

function parseJson(text: string | null): Json {
  if (!text) return {};
  try {
    return asRecord(JSON.parse(text)) ?? {};
  } catch {
    return {};
  }
}

function activityOf(raw: unknown): Activity | null {
  const a = asRecord(raw);
  const id = a && str(a, "tool_use_id");
  const name = a && str(a, "tool_name");
  if (!a || !id || !name) return null;
  const ordinal = num(a, "assistant_message_ordinal") ?? 0;
  const input = parseJson(str(a, "input_json"));
  if (AGENT_TOOLS.has(name)) {
    const status = str(a, "agent_status");
    return {
      id,
      ordinal,
      item: {
        kind: "agent",
        agent: {
          id,
          description: str(a, "agent_description") ?? str(input, "description"),
          model: str(a, "agent_model") ?? str(input, "model"),
          running: status === "running",
          failed: status === "failed" || status === "stopped" || status === "killed" || status === "error",
          lastTool: str(a, "agent_last_tool_name"),
          lastTarget: null,
        },
      },
    };
  }
  return { id, ordinal, item: { kind: "tool", name, target: targetOf(input, name) ?? str(a, "summary") } };
}

function roleOf(raw: string | null): "user" | "assistant" | "system" {
  return raw === "User" ? "user" : raw === "Assistant" ? "assistant" : "system";
}

/** Group runs of subagent entries into one card, in order. */
function collapseAgents(items: TimelineItem[]): TimelineItem[] {
  const out: TimelineItem[] = [];
  for (const item of items) {
    const last = out[out.length - 1];
    if (item.kind === "agents" && last?.kind === "agents") {
      out[out.length - 1] = { ...last, agents: [...last.agents, ...item.agents] };
    } else {
      out.push(item);
    }
  }
  return out;
}

export function buildTimeline(snapshot: Pick<ChatSnapshot, "messages" | "completed_turns">): TimelineItem[] {
  const messages = snapshot.messages
    .map((m) => asRecord(m))
    .filter((m): m is Json => m !== null && str(m, "id") !== null);
  const indexOf = new Map(messages.map((m, i) => [str(m, "id") ?? "", i]));

  // Where each activity renders: after the message at this index.
  const after = new Map<number, Activity[]>();
  const turns = (Array.isArray(snapshot.completed_turns) ? snapshot.completed_turns : [])
    .map((t) => asRecord(t))
    .filter((t): t is Json => t !== null);
  let boundary = 0;
  for (const turn of turns) {
    const last = indexOf.get(str(turn, "message_id") ?? "");
    if (last === undefined) continue;
    let userIdx = -1;
    for (let i = last; i >= boundary; i--) {
      if (str(messages[i], "role") === "User") {
        userIdx = i;
        break;
      }
    }
    const assistantAt: number[] = [];
    for (let i = userIdx + 1; i <= last; i++) if (str(messages[i], "role") === "Assistant") assistantAt.push(i);
    for (const raw of arr(turn, "activities")) {
      const activity = activityOf(raw);
      if (!activity) continue;
      const position =
        userIdx === -1 ? last : activity.ordinal === 0 ? userIdx : (assistantAt[activity.ordinal - 1] ?? last);
      after.set(position, [...(after.get(position) ?? []), activity]);
    }
    boundary = last + 1;
  }

  const items: TimelineItem[] = [];
  messages.forEach((m, i) => {
    const id = str(m, "id") ?? String(i);
    const text = str(m, "content") ?? "";
    if (text.trim()) items.push({ kind: "message", id, role: roleOf(str(m, "role")), text });
    for (const a of after.get(i) ?? []) {
      items.push(
        a.item.kind === "tool"
          ? { kind: "tool", id: a.id, name: a.item.name, target: a.item.target }
          : { kind: "agents", id: a.id, agents: [a.item.agent] },
      );
    }
  });
  return collapseAgents(items);
}

/** Ids of every tool activity in a timeline, so the live rows can skip what is already persisted. */
export function persistedToolIds(items: readonly TimelineItem[]): Set<string> {
  const ids = new Set<string>();
  for (const item of items) {
    if (item.kind === "tool") ids.add(item.id);
    if (item.kind === "agents") for (const a of item.agents) ids.add(a.id);
  }
  return ids;
}

/** The live tools as timeline items: tool lines, then one card for the subagents. */
export function liveItems(tools: readonly LiveTool[], persisted: ReadonlySet<string>): TimelineItem[] {
  const items: TimelineItem[] = [];
  for (const t of tools) {
    if (persisted.has(t.id)) continue;
    if (t.isAgent) {
      items.push({
        kind: "agents",
        id: t.id,
        agents: [
          {
            id: t.id,
            description: t.description,
            model: t.model,
            running: !t.done,
            failed: false,
            lastTool: t.lastTool,
            lastTarget: t.lastTarget,
          },
        ],
      });
    } else {
      items.push({ kind: "tool", id: t.id, name: t.name, target: t.target });
    }
  }
  return collapseAgents(items);
}
