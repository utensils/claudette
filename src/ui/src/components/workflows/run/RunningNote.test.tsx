// @vitest-environment happy-dom
// Where something is about to be removed, it says that a workflow runs there.
import "../../../i18n";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("../../../hooks/useWorkspaceLifecycle", () => ({
  useWorkspaceLifecycle: () => ({ archive: vi.fn(), restore: vi.fn() }),
}));

import { useAppStore } from "../../../stores/useAppStore";
import { ChatErrorBanner } from "../../chat/ChatErrorBanner";
import { RemoveRepoModal } from "../../modals/RemoveRepoModal";

describe("a running workflow is mentioned", () => {
  it("by the missing-worktree banner and by removing a repository", async () => {
    useAppStore.setState({
      modalData: { repoId: "repo", repoName: "repo" },
      workspaces: [],
      activeWorkflowRuns: [
        { id: "r", workspace_id: "w", repository_id: "repo", title: "Careful change" },
      ] as never,
    });
    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () =>
      root.render(
        <ChatErrorBanner message="Workspace directory is missing: /x" workspaceId="w" sessionId={null} />,
      ),
    );
    expect(host.textContent).toContain("A workflow is running: Careful change.");
    await act(async () => root.render(<RemoveRepoModal />));
    expect(document.body.textContent).toContain("A workflow is running: Careful change.");
    await act(async () => root.unmount());
  });
});
