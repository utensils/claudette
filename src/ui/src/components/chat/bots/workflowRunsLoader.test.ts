import { beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowRunDetail } from "../../../types/workflowRuns";
import { run, workspace, WS } from "./fixtures";
import { loadWorkflowRuns } from "./workflowRunsLoader";

const mocks = vi.hoisted(() => ({ listWorkflowRuns: vi.fn() }));
vi.mock("../../../services/tauri/workflowRuns", () => ({
  listWorkflowRuns: mocks.listWorkflowRuns,
  getWorkflowRun: vi.fn(),
}));

const failed = () => useAppStore.getState().workflowRunsFailed[WS] === true;

describe("reading a workspace's runs twice at once", () => {
  let reads: { resolve: (runs: WorkflowRunDetail[]) => void; reject: (err: unknown) => void }[];
  beforeEach(() => {
    reads = [];
    mocks.listWorkflowRuns.mockReset().mockImplementation(
      () => new Promise((resolve, reject) => reads.push({ resolve, reject })),
    );
    vi.spyOn(console, "warn").mockImplementation(() => {});
    useAppStore.setState({ workspaces: [workspace()], workflowRuns: {}, workflowRunsFailed: {} });
  });

  it("does not report an older failure after a newer read worked", async () => {
    const older = loadWorkflowRuns(WS);
    const newer = loadWorkflowRuns(WS);
    reads[1]!.resolve([run()]);
    await newer;
    reads[0]!.reject("locked");
    await older;
    expect(failed()).toBe(false);
    expect(useAppStore.getState().workflowRuns[WS]).toHaveLength(1);
  });

  it("keeps a newer failure when an older read works after it", async () => {
    const older = loadWorkflowRuns(WS);
    const newer = loadWorkflowRuns(WS);
    reads[1]!.reject("locked");
    await newer;
    reads[0]!.resolve([]);
    await older;
    expect(failed()).toBe(true);
  });

  it("reports the last read when they end in order", async () => {
    const older = loadWorkflowRuns(WS);
    const newer = loadWorkflowRuns(WS);
    reads[0]!.reject("locked");
    await older;
    expect(failed()).toBe(true);
    reads[1]!.resolve([]);
    await newer;
    expect(failed()).toBe(false);
  });
});
