// @vitest-environment happy-dom
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { WorkflowsView } from "./WorkflowsView";

const mounts = vi.hoisted(() => ({ page: 0 }));
vi.mock("./WorkflowsPage", () => ({
  WorkflowsPage: () => {
    useState(() => ++mounts.page);
    return <p>the editor</p>;
  },
}));
vi.mock("../run/WorkflowRunPage", () => ({
  WorkflowRunPage: ({ runId }: { runId: string }) => <p>page of {runId}</p>,
}));

describe("WorkflowsView", () => {
  afterEach(cleanupUi);

  it("keeps an open editor mounted while a run's page is in front", async () => {
    useAppStore.setState({ workflowsRunId: null });
    const { container } = await renderUi(<WorkflowsView open keep />);
    await actUi(async () => {});
    await actUi(async () => useAppStore.setState({ workflowsRunId: "run-1" }));
    await actUi(async () => {});
    expect(container.textContent).toContain("page of run-1");
    expect(container.textContent).toContain("the editor");
    await actUi(async () => useAppStore.setState({ workflowsRunId: null }));
    expect(mounts.page).toBe(1);
  });
});
