import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { Workspace } from "../../../types/workspace";
import { watchDocumentPaneWorkspace } from "./paneWorkspaceGuard";

function makeWorkspace(overrides: Partial<Workspace> = {}): Workspace {
  return {
    id: "ws-a",
    repository_id: "repo-1",
    name: "feature",
    branch_name: "james/feature",
    worktree_path: "/tmp/feature",
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "1700000000",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
    ...overrides,
  };
}

let stop: (() => void) | null = null;

beforeEach(() => {
  useAppStore.setState({
    workspaces: [makeWorkspace(), makeWorkspace({ id: "ws-b" })],
    selectedWorkspaceId: "ws-a",
    documentPane: null,
    documentPaneWorkspaceId: null,
  });
  stop = watchDocumentPaneWorkspace();
});

afterEach(() => {
  stop?.();
  stop = null;
});

describe("watchDocumentPaneWorkspace", () => {
  it("closes the pane when its workspace is removed", () => {
    useAppStore.getState().openDocumentPane("d1");
    useAppStore.setState({ workspaces: [makeWorkspace({ id: "ws-b" })] });
    expect(useAppStore.getState().documentPane).toBeNull();
    expect(useAppStore.getState().documentPaneWorkspaceId).toBeNull();
  });

  it("keeps the pane while its workspace exists", () => {
    useAppStore.getState().openDocumentPane("d1");
    useAppStore.setState({ workspaces: [makeWorkspace()] });
    expect(useAppStore.getState().documentPane?.documentId).toBe("d1");
  });

  it("stops watching when unsubscribed", () => {
    useAppStore.getState().openDocumentPane("d1");
    stop?.();
    stop = null;
    useAppStore.setState({ workspaces: [] });
    expect(useAppStore.getState().documentPane).not.toBeNull();
  });
});
