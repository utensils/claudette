import { beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { Workspace } from "../../../types/workspace";
import { askAboutSelection, selectionMatchesShown, type ShownDocument } from "./askAboutSelection";
import { MAX_DOC_REFS_PER_MESSAGE } from "./docRefBlock";

const DOC = "3f1c2a4e-9b7d-4c1a-8e2f-0a1b2c3d4e5f";
const OTHER_DOC = "11111111-2222-4333-8444-555555555555";
const WS = "ws-1";
const SESSION = "session-1";

const shown: ShownDocument = { documentId: DOC, version: 2, title: "Plan" };

function workspace(remote: string | null): Workspace {
  return {
    id: WS,
    repository_id: "r1",
    name: "ws",
    branch_name: "branch",
    worktree_path: null,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    input_values: null,
    remote_connection_id: remote,
  };
}

describe("selectionMatchesShown", () => {
  it("accepts the document and version on screen", () => {
    expect(selectionMatchesShown({ documentId: DOC, version: 2, quote: "q" }, shown)).toBe(true);
  });

  it("ignores another version of the same document", () => {
    expect(selectionMatchesShown({ documentId: DOC, version: 1, quote: "q" }, shown)).toBe(false);
  });

  it("ignores another document", () => {
    expect(selectionMatchesShown({ documentId: OTHER_DOC, version: 2, quote: "q" }, shown)).toBe(
      false,
    );
  });

  it("ignores a selection while nothing is shown, and a cleared selection", () => {
    expect(
      selectionMatchesShown({ documentId: DOC, version: 2, quote: "q" }, { ...shown, version: null }),
    ).toBe(false);
    expect(selectionMatchesShown({ documentId: DOC, version: 2, quote: "" }, shown)).toBe(false);
  });
});

describe("askAboutSelection", () => {
  beforeEach(() => {
    useAppStore.setState({
      composerDocRefs: {},
      documentPaneWorkspaceId: WS,
      workspaces: [workspace(null)],
      selectedSessionIdByWorkspaceId: { [WS]: SESSION },
    });
  });

  it("adds a quoted pill to the session selected in the pane's workspace", () => {
    const result = askAboutSelection(
      useAppStore.getState(),
      { documentId: DOC, version: 2, quote: "840 ms" },
      shown,
    );
    expect(result).toBe("added");
    expect(useAppStore.getState().composerDocRefs[SESSION]).toMatchObject([
      { documentId: DOC, version: 2, title: "Plan", quote: "840 ms" },
    ]);
  });

  it("adds nothing for a selection from another version or document", () => {
    const state = useAppStore.getState();
    expect(askAboutSelection(state, { documentId: DOC, version: 1, quote: "old" }, shown)).toBe(
      "mismatch",
    );
    expect(
      askAboutSelection(state, { documentId: OTHER_DOC, version: 2, quote: "other" }, shown),
    ).toBe("mismatch");
    expect(useAppStore.getState().composerDocRefs[SESSION]).toBeUndefined();
  });

  it("adds nothing in a remote workspace", () => {
    useAppStore.setState({ workspaces: [workspace("conn-1")] });
    expect(
      askAboutSelection(useAppStore.getState(), { documentId: DOC, version: 2, quote: "q" }, shown),
    ).toBe("no_session");
  });

  it("adds the same quote once, and stops at the cap", () => {
    const ask = (quote: string) =>
      askAboutSelection(useAppStore.getState(), { documentId: DOC, version: 2, quote }, shown);
    expect(ask("same")).toBe("added");
    expect(ask("same")).toBe("duplicate");
    for (let i = 1; i < MAX_DOC_REFS_PER_MESSAGE; i++) expect(ask(`q${i}`)).toBe("added");
    expect(ask("one too many")).toBe("full");
    expect(useAppStore.getState().composerDocRefs[SESSION]).toHaveLength(MAX_DOC_REFS_PER_MESSAGE);
  });
});
