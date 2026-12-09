import { describe, expect, it } from "vitest";
import { chatSnapshot } from "../dev/fixtures";
import { applyStreamEvent, EMPTY_TURN } from "./stream";
import { buildTimeline, liveItems, persistedToolIds } from "./timeline";

describe("buildTimeline", () => {
  it("puts tool lines after the user's message and collapses subagents into one entry", () => {
    const items = buildTimeline(chatSnapshot() as never);
    expect(items.map((i) => i.kind)).toEqual(["message", "tool", "tool", "tool", "agents", "message"]);
    const agents = items.find((i) => i.kind === "agents");
    expect(agents?.kind === "agents" && agents.agents.map((a) => a.running)).toEqual([true, false]);
  });

  it("places an activity after the assistant message its ordinal names", () => {
    const snap = chatSnapshot() as ReturnType<typeof chatSnapshot>;
    snap.messages.splice(1, 0, { ...snap.messages[1], id: "m1b", role: "Assistant", content: "First, a look." });
    snap.completed_turns[0].activities[0] = { ...snap.completed_turns[0].activities[0], assistant_message_ordinal: 1 };
    const ids = buildTimeline(snap as never).map((i) => i.id);
    // Ordinal 0 runs right after the user's message; ordinal 1 after the first assistant message.
    expect(ids.indexOf("t2")).toBe(ids.indexOf("m1") + 1);
    expect(ids.indexOf("t1")).toBe(ids.indexOf("m1b") + 1);
  });

  it("drops live tools that are already persisted", () => {
    const items = buildTimeline(chatSnapshot() as never);
    let turn = applyStreamEvent(EMPTY_TURN, {
      Stream: { type: "assistant", message: { content: [{ type: "tool_use", id: "t1", name: "Grep", input: {} }, { type: "tool_use", id: "new", name: "Bash", input: { command: "ls" } }] } },
    });
    turn = applyStreamEvent(turn, { Stream: { type: "user", message: { content: [{ type: "tool_result", tool_use_id: "new" }] } } });
    const live = liveItems(turn.tools, persistedToolIds(items));
    expect(live.map((i) => (i.kind === "tool" ? i.id : i.kind))).toEqual(["new"]);
  });
});

describe("applyStreamEvent", () => {
  const assistant = (content: unknown[], parent?: string) => ({
    Stream: { type: "assistant", parent_tool_use_id: parent, message: { content } },
  });

  it("replaces the draft with each event's full text", () => {
    let t = applyStreamEvent(EMPTY_TURN, assistant([{ type: "text", text: "Hel" }]));
    t = applyStreamEvent(t, assistant([{ type: "text", text: "Hello" }]));
    expect(t.text).toBe("Hello");
  });

  it("keeps a subagent's text out of the chat and uses its tool as the parent's live line", () => {
    let t = applyStreamEvent(EMPTY_TURN, assistant([{ type: "tool_use", id: "a1", name: "Agent", input: { description: "Explore", model: "claude-haiku-5-5" } }]));
    t = applyStreamEvent(t, assistant([{ type: "text", text: "child chatter" }, { type: "tool_use", id: "c1", name: "Read", input: { file_path: "a.rs" } }], "a1"));
    expect(t.text).toBe("");
    expect(t.tools).toHaveLength(1);
    expect(t.tools[0]).toMatchObject({ isAgent: true, model: "claude-haiku-5-5", lastTool: "Read", lastTarget: "a.rs", done: false });
  });

  it("ends the turn on a result or an exit, and ignores what it does not know", () => {
    expect(applyStreamEvent(EMPTY_TURN, { Stream: { type: "result" } }).ended).toBe(true);
    expect(applyStreamEvent(EMPTY_TURN, { ProcessExited: 0 }).ended).toBe(true);
    expect(applyStreamEvent(EMPTY_TURN, { Stream: { type: "mystery" } })).toBe(EMPTY_TURN);
    expect(applyStreamEvent(EMPTY_TURN, "nope")).toBe(EMPTY_TURN);
  });
});
