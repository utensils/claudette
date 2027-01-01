import { beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import { openCommit } from "./runLinks";

const loadDiffFiles = vi.hoisted(() => vi.fn());
vi.mock("../../../services/tauri/diff", async (original) => ({
  ...(await original<object>()),
  loadDiffFiles,
}));

const commits = [{ hash: "abc", files: [{ path: "a.rs" }, { path: "b.rs" }] }];

describe("openCommit", () => {
  beforeEach(() => {
    useAppStore.setState({
      workflowsOpen: true,
      workflowsRunId: "run-1",
      selectedWorkspaceId: null,
      settingsOpen: false,
      diffSelectedFile: null,
      diffSelectedCommitHash: null,
      rightSidebarVisible: false,
    });
    loadDiffFiles.mockResolvedValue({ commits });
  });

  it("shows the commit's first file beside its changes", async () => {
    expect(await openCommit("ws-1", "abc")).toBe("opened");
    const s = useAppStore.getState();
    expect([s.selectedWorkspaceId, s.diffSelectedFile, s.diffSelectedCommitHash]).toEqual(["ws-1", "a.rs", "abc"]);
    expect([s.workflowsOpen, s.rightSidebarVisible]).toEqual([false, true]);
    expect(s.rightSidebarTabByWorkspace["ws-1"]).toBe("changes");
  });

  it("says when the commit is gone, and stays", async () => {
    expect(await openCommit("ws-1", "old")).toBe("gone");
    expect(useAppStore.getState().workflowsOpen).toBe(true);
  });

  it("does not pull back an owner who went elsewhere meanwhile", async () => {
    loadDiffFiles.mockImplementation(async () => {
      useAppStore.setState({ workflowsOpen: false });
      return { commits };
    });
    expect(await openCommit("ws-1", "abc")).toBe("left");
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
  });
});
