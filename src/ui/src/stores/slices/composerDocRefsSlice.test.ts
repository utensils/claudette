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
