import { describe, expect, it } from "vitest";
import type { AgentStatusState } from "../../utils/agentStatusState";
import { dashboardMascotPose, type DashboardEntry } from "./dashboardModel";

function entry(id: string, status: AgentStatusState): DashboardEntry {
  return {
    id,
    name: id,
    branch: `b/${id}`,
    repoId: "r1",
    repoName: "repo",
    status,
    lastUsed: "2026-12-01T00:00:00Z",
  };
}

describe("dashboardMascotPose", () => {
  it("is idle with no workspaces or only quiet ones", () => {
    expect(dashboardMascotPose([])).toBe("idle");
    expect(dashboardMascotPose([entry("a", "idle"), entry("b", "stopped")])).toBe("idle");
  });

  it("is working while any agent runs, even with work to review", () => {
    expect(
      dashboardMascotPose([entry("a", "done"), entry("b", "running")]),
    ).toBe("working");
  });

  it("is done when nothing runs but a finished session or plan waits for review", () => {
    expect(dashboardMascotPose([entry("a", "done"), entry("b", "idle")])).toBe("done");
    expect(dashboardMascotPose([entry("a", "plan")])).toBe("done");
  });

  it("leaves needs-you to the needs-you panel", () => {
    expect(dashboardMascotPose([entry("a", "needs-you")])).toBe("idle");
  });
});
