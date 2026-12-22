import { beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../useAppStore";
import type { ChatSession } from "../../types/chat";

function makeSession(id: string, wsId: string): ChatSession {
  return {
    id,
    workspace_id: wsId,
    session_id: null,
    name: `session-${id}`,
    name_edited: false,
    turn_count: 0,
    sort_order: 0,
    status: "Active",
    created_at: "2026-01-01T00:00:00Z",
    archived_at: null,
    cli_invocation: null,
    agent_status: "Idle",
    needs_attention: false,
    attention_kind: null,
  };
}

const DOC = "3f1c2a4e-9b7d-4c1a-8e2f-0a1b2c3d4e5f";
const A = "session-a";
const B = "session-b";

const quote = (q: string) => ({ documentId: DOC, title: "Plan", version: 2, quote: q });

describe("composerDocRefsSlice", () => {
  beforeEach(() => {
    useAppStore.setState({ composerDocRefs: {} });
  });

  it("keeps each session's pills separate", () => {
    const s = useAppStore.getState();
    s.addComposerDocRef(A, quote("a"));
    s.addComposerDocRef(B, quote("b"));
    const refs = useAppStore.getState().composerDocRefs;
    expect(refs[A]?.map((r) => r.quote)).toEqual(["a"]);
    expect(refs[B]?.map((r) => r.quote)).toEqual(["b"]);
  });

  it("removes one pill by key", () => {
    const s = useAppStore.getState();
    s.addComposerDocRef(A, quote("one"));
    s.addComposerDocRef(A, quote("two"));
    const [first] = useAppStore.getState().composerDocRefs[A]!;
    s.removeComposerDocRef(A, first.key);
    expect(useAppStore.getState().composerDocRefs[A]?.map((r) => r.quote)).toEqual(["two"]);
  });

  it("hands the pills over once on send and clears only that session", () => {
    const s = useAppStore.getState();
    s.addComposerDocRef(A, quote("a"));
    s.addComposerDocRef(B, quote("b"));
    expect(s.takeComposerDocRefs(A)).toEqual([quote("a")]);
    expect(useAppStore.getState().takeComposerDocRefs(A)).toEqual([]);
    expect(useAppStore.getState().composerDocRefs[B]).toHaveLength(1);
  });

  it("refuses an invalid reference", () => {
    expect(
      useAppStore.getState().addComposerDocRef(A, { ...quote("q"), documentId: "nope" }),
    ).toBe("invalid");
    expect(useAppStore.getState().composerDocRefs[A]).toBeUndefined();
  });

  it("drops a session's pills when the session is archived", () => {
    useAppStore.setState({ sessionsByWorkspace: { ws: [makeSession(A, "ws")] } });
    useAppStore.getState().addComposerDocRef(A, quote("a"));
    useAppStore.getState().removeChatSession(A);
    expect(useAppStore.getState().composerDocRefs[A]).toBeUndefined();
  });
});

describe("composer choices", () => {
  const pick = (id: string, over: Record<string, unknown> = {}) => ({
    optionId: id,
    optionName: `Option ${id}`,
    caption: "Missed runs",
    ...over,
  });

  beforeEach(() => {
    useAppStore.setState({ composerDocRefs: {} });
  });

  it("adds a choice pill without sending anything", () => {
    expect(useAppStore.getState().addComposerChoice(A, pick("B"))).toBe("added");
    expect(useAppStore.getState().composerDocRefs[A]).toMatchObject([
      { optionId: "B", optionName: "Option B", caption: "Missed runs", documentId: null },
    ]);
  });

  it("keeps one pick per block and a pick from another block beside it", () => {
    const s = useAppStore.getState();
    s.addComposerChoice(A, pick("A"));
    s.addComposerChoice(A, pick("B"));
    s.addComposerChoice(A, pick("C", { caption: "Another block" }));
    expect(useAppStore.getState().composerDocRefs[A]?.map((r) => "optionId" in r && r.optionId)).toEqual([
      "B",
      "C",
    ]);
  });

  it("treats the same pick twice as a duplicate", () => {
    const s = useAppStore.getState();
    s.addComposerChoice(A, pick("B"));
    expect(s.addComposerChoice(A, pick("B"))).toBe("duplicate");
    expect(useAppStore.getState().composerDocRefs[A]).toHaveLength(1);
  });

  it("records the document and version a choice came from", () => {
    useAppStore.getState().addComposerChoice(A, pick("B", { documentId: DOC, version: 3 }));
    expect(useAppStore.getState().composerDocRefs[A]).toMatchObject([{ documentId: DOC, version: 3 }]);
  });

  it("refuses an invalid choice", () => {
    const s = useAppStore.getState();
    expect(s.addComposerChoice(A, pick(""))).toBe("invalid");
    expect(s.addComposerChoice(A, pick("B", { documentId: "nope", version: 1 }))).toBe("invalid");
    expect(useAppStore.getState().composerDocRefs[A]).toBeUndefined();
  });

  it("shares the document pills' cap, hands over once on send and clears on close", () => {
    const s = useAppStore.getState();
    for (let i = 0; i < 10; i++) s.addComposerChoice(A, pick(`o${i}`, { caption: `block ${i}` }));
    expect(useAppStore.getState().addComposerChoice(A, pick("x", { caption: "one more" }))).toBe("full");
    const taken = useAppStore.getState().takeComposerDocRefs(A);
    expect(taken).toHaveLength(10);
    expect(taken[0]).not.toHaveProperty("key");
    expect(useAppStore.getState().composerDocRefs[A]).toBeUndefined();

    useAppStore.setState({ sessionsByWorkspace: { ws: [makeSession(A, "ws")] } });
    useAppStore.getState().addComposerChoice(A, pick("B"));
    useAppStore.getState().removeChatSession(A);
    expect(useAppStore.getState().composerDocRefs[A]).toBeUndefined();
  });
});
