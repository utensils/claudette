import { beforeEach, describe, expect, it, vi } from "vitest";
import "../../../i18n";

const mocks = vi.hoisted(() => ({
  listWorkflowRunsEndedBy: vi.fn(),
  ask: vi.fn(),
}));

vi.mock("../../../services/tauri/workflowRuns", () => mocks);
vi.mock("@tauri-apps/plugin-dialog", () => mocks);

import { confirmEndsWorkflowRuns } from "./confirmEndsRuns";

const ending = { kind: "sleep", workspace_id: "w1" } as const;

describe("confirmEndsWorkflowRuns", () => {
  beforeEach(() => vi.clearAllMocks());

  it("goes on without asking when nothing would stop", async () => {
    mocks.listWorkflowRunsEndedBy.mockResolvedValue([]);
    await expect(confirmEndsWorkflowRuns(ending)).resolves.toBe(true);
    expect(mocks.ask).not.toHaveBeenCalled();
  });

  it("names what would stop and takes no for an answer", async () => {
    mocks.listWorkflowRunsEndedBy.mockResolvedValue([{ title: "Careful change", workflow_id: "c" }]);
    mocks.ask.mockResolvedValue(false);
    await expect(confirmEndsWorkflowRuns(ending)).resolves.toBe(false);
    expect(mocks.ask.mock.calls[0][0]).toContain("Careful change");
  });
});
