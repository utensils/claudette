import { beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { Workspace } from "../../../types/workspace";
import { chooseFromDocument, handleDocumentChoice } from "./chooseFromDocument";

const DOC = "3f1c2a4e-9b7d-4c1a-8e2f-0a1b2c3d4e5f";
const WS = "ws-1";
const SESSION = "session-1";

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

const pick = (optionId: string, optionName: string) => ({
  optionId,
  optionName,
  caption: "Missed runs",
  documentId: DOC,
  version: 3,
});

describe("chooseFromDocument", () => {
  beforeEach(() => {
    useAppStore.setState({
      composerDocRefs: {},
      documentPaneWorkspaceId: WS,
      workspaces: [workspace(null)],
      selectedSessionIdByWorkspaceId: { [WS]: SESSION },
    });
  });

  it("puts a choice pill with the document and version in the pane's chat composer, and sends nothing", () => {
    expect(chooseFromDocument(useAppStore.getState(), pick("B", "Catch up"))).toBe("added");
    expect(useAppStore.getState().composerDocRefs[SESSION]).toMatchObject([
      { optionId: "B", optionName: "Catch up", caption: "Missed runs", documentId: DOC, version: 3 },
    ]);
  });

  it("replaces the earlier pick of the same block (D27)", () => {
    chooseFromDocument(useAppStore.getState(), pick("A", "Skip"));
    chooseFromDocument(useAppStore.getState(), pick("B", "Catch up"));
    const refs = useAppStore.getState().composerDocRefs[SESSION];
    expect(refs).toHaveLength(1);
    expect(refs[0]).toMatchObject({ optionId: "B" });
  });

  it("adds nothing without a local chat beside the pane", () => {
    useAppStore.setState({ workspaces: [workspace("conn-1")] });
    expect(chooseFromDocument(useAppStore.getState(), pick("B", "Catch up"))).toBe("no_session");
    useAppStore.setState({ workspaces: [workspace(null)], documentPaneWorkspaceId: null });
    expect(chooseFromDocument(useAppStore.getState(), pick("B", "Catch up"))).toBe("no_session");
    expect(useAppStore.getState().composerDocRefs[SESSION]).toBeUndefined();
  });

  it("says why when there is no chat to answer in", () => {
    const addToast = vi.fn();
    useAppStore.setState({ documentPaneWorkspaceId: null, addToast });
    handleDocumentChoice(pick("B", "Catch up"));
    expect(addToast).toHaveBeenCalledTimes(1);
  });

  it("logs one debug line, and no toast, when the composer refuses the pick", () => {
    const debug = vi.spyOn(console, "debug").mockImplementation(() => {});
    const addToast = vi.fn();
    useAppStore.setState({ addToast, addComposerChoice: () => "invalid" });
    handleDocumentChoice(pick("B", "Catch up"));
    expect(addToast).not.toHaveBeenCalled();
    expect(debug).toHaveBeenCalledTimes(1);
    debug.mockRestore();
  });
});
