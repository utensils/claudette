import { arr, asRecord, str, type Json } from "../client/decode";
import { targetOf } from "./pending";

// The live part of a chat: what the agent has said and done since the last
// persisted turn, built from the `agent-stream` events the host forwards
// (`AgentEvent` in src/agent/types.rs). Each assistant event carries the whole
// current content array, not a delta, so the draft is replaced, never appended.

export interface LiveTool {
  id: string;
  name: string;
  target: string | null;
  /** The model a subagent runs on, when its tool input names one. */
  model: string | null;
  description: string | null;
  isAgent: boolean;
  done: boolean;
  /** The subagent's latest tool, from its own events. */
  lastTool: string | null;
  lastTarget: string | null;
}

export interface LiveTurn {
  text: string;
  tools: LiveTool[];
  /** The turn finished (a `result` event) or the process exited. */
  ended: boolean;
}

export const EMPTY_TURN: LiveTurn = { text: "", tools: [], ended: false };

export const AGENT_TOOLS = new Set(["Agent", "Task"]);

/** Fold one event into the live turn. Unknown events change nothing. */
export function applyStreamEvent(turn: LiveTurn, event: unknown): LiveTurn {
  const e = asRecord(event);
  if (!e) return turn;
  if ("ProcessExited" in e) return { ...turn, ended: true };
  const stream = asRecord(e.Stream);
  if (!stream) return turn;
  const parent = str(stream, "parent_tool_use_id");

  if (stream.type === "result") return { ...turn, ended: true };

  if (stream.type === "user") {
    // A tool result: the tool (or subagent) it answers is done.
    const message = asRecord(stream.message);
    const ids = new Set<string>();
    for (const block of Array.isArray(message?.content) ? (message.content as unknown[]) : []) {
      const b = asRecord(block);
      if (b?.type === "tool_result") {
        const id = str(b, "tool_use_id");
        if (id) ids.add(id);
      }
    }
    if (ids.size === 0 || parent) return turn;
    return { ...turn, tools: turn.tools.map((t) => (ids.has(t.id) ? { ...t, done: true } : t)) };
  }

  if (stream.type !== "assistant") return turn;
  const message = asRecord(stream.message);
  const content = message?.content;
  if (typeof content === "string") return parent ? turn : { ...turn, text: content, ended: false };

  let text = parent ? turn.text : "";
  let sawText = false;
  let tools = turn.tools;
  for (const block of arr(message ?? {}, "content")) {
    const b = asRecord(block);
    if (!b) continue;
    if (b.type === "text" && typeof b.text === "string" && !parent) {
      text += b.text;
      sawText = true;
    } else if (b.type === "tool_use") {
      const id = str(b, "id");
      const name = str(b, "name");
      if (!id || !name) continue;
      if (parent) {
        // A subagent's own tool call: it is the parent's "latest" line.
        tools = tools.map((t) => (t.id === parent ? { ...t, lastTool: name, lastTarget: targetOf(asRecord(b.input) ?? {}, name) } : t));
      } else if (!tools.some((t) => t.id === id)) {
        const input = asRecord(b.input) ?? {};
        tools = [
          ...tools,
          {
            id,
            name,
            target: targetOf(input, name),
            model: str(input, "model"),
            description: str(input, "description"),
            isAgent: AGENT_TOOLS.has(name),
            done: false,
            lastTool: null,
            lastTarget: null,
          },
        ];
      }
    }
  }
  return { text: parent ? turn.text : sawText ? text : turn.text, tools, ended: false };
}

export type { Json };
