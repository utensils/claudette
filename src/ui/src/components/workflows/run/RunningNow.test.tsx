// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({ openWorkflowRun: vi.fn() }));
vi.mock("./openWorkflowRun", () => mocks);

import { useAppStore } from "../../../stores/useAppStore";
import { RunningNow } from "./RunningNow";

describe("RunningNow", () => {
  it("lists the workflows at work and opens one", async () => {
    useAppStore.setState({ activeWorkflowRuns: [] });
    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => root.render(<RunningNow />));
    expect(host.innerHTML).toBe("");
    await act(async () => {
      useAppStore.setState({
        activeWorkflowRuns: [
          {
            id: "run-1",
            workspace_id: "w",
            workspace_name: "fix-parser",
            title: "Careful change",
            workflow_id: "careful",
            status: "needs_owner",
            current_step: "check_plan",
            sleeping: true,
          },
        ] as never,
      });
    });
    expect(host.textContent).toContain("Waiting for you");
    expect(host.textContent).toContain("fix-parser");
    expect(host.textContent).toContain("Workspace asleep");
    // Woken since the list was read.
    await act(async () => {
      useAppStore.setState({ workspaces: [{ id: "w", sleeping: false }] as never });
    });
    expect(host.textContent).not.toContain("Workspace asleep");
    await act(async () => host.querySelector("button")!.click());
    expect(mocks.openWorkflowRun).toHaveBeenCalledWith("run-1");
    await act(async () => root.unmount());
  });
});
