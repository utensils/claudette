import { describe, expect, it } from "vitest";
import type { DocumentRecord, DocumentStatus } from "../../../types/documents";
import { DRAFT_LIFECYCLE } from "../lifecycleFixture";
import { canAccept, clipText, MAX_META_TEXT } from "./statusModel";

function rec(status: DocumentStatus, current = 3): DocumentRecord {
  return {
    id: "d",
    title: "T",
    description: "",
    tags: [],
    current_version: current,
    pinned: false,
    archived: false,
    provenance: {
      harness: null,
      repository_id: null,
      repository_name: null,
      workspace_id: null,
      workspace_name: null,
      chat_session_id: null,
      chat_message_id: null,
    },
    created_at: "",
    updated_at: "",
    ...DRAFT_LIFECYCLE,
    status,
  };
}

describe("canAccept", () => {
  it("is true only for the current version of a draft or in-review document", () => {
    expect(canAccept(rec("draft"), 3, "d")).toBe(true);
    expect(canAccept(rec("in-review"), 3, "d")).toBe(true);
    expect(canAccept(rec("accepted"), 3, "d")).toBe(false);
    expect(canAccept(rec("superseded"), 3, "d")).toBe(false);
    expect(canAccept(rec("draft"), 2, "d")).toBe(false);
    expect(canAccept(rec("draft"), null, "d")).toBe(false);
    expect(canAccept(null, 3, "d")).toBe(false);
    // The previous document's record, paired with a new id for one render.
    expect(canAccept(rec("draft"), 3, "other")).toBe(false);
  });
});

describe("clipText", () => {
  it("flattens whitespace and clips long values", () => {
    expect(clipText("a\n  b")).toBe("a b");
    const out = clipText("x".repeat(500));
    expect(out).toHaveLength(MAX_META_TEXT);
    expect(out.endsWith("…")).toBe(true);
  });
});
