// @vitest-environment happy-dom

import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../services/tauri/metrics", () => ({
  getWorkspaceUsageTotals: vi.fn(),
}));

import i18n from "../../i18n";
import { getWorkspaceUsageTotals } from "../../services/tauri/metrics";
import { useAppStore } from "../../stores/useAppStore";
import type { Workspace } from "../../types/workspace";
import type { WorkspaceUsageTotals } from "../../types/metrics";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { formatWorkspaceTotals, useWorkspaceUsageTotals } from "./workspaceUsageTotals";

const t = i18n.getFixedT("en", "chat");

describe("formatWorkspaceTotals", () => {
  it("joins chats, tokens and cost with middle dots", () => {
    expect(
      formatWorkspaceTotals(
        { workspaceId: "w", chatCount: 3, totalTokens: 2_840_000, costUsd: 7.9 },
        t,
      ),
    ).toBe("3 chats · 2.8M tok · $7.90");
  });

  it("uses the singular for one chat", () => {
    expect(
      formatWorkspaceTotals(
        { workspaceId: "w", chatCount: 1, totalTokens: 1200, costUsd: 0.5 },
        t,
      ),
    ).toBe("1 chat · 1.2k tok · $0.50");
  });

  it("drops zero token and cost segments", () => {
    expect(
      formatWorkspaceTotals(
        { workspaceId: "w", chatCount: 2, totalTokens: 0, costUsd: 0 },
        t,
      ),
    ).toBe("2 chats");
  });

  it("hides the line when totals are unavailable or empty", () => {
    expect(formatWorkspaceTotals(null, t)).toBeNull();
    expect(formatWorkspaceTotals(undefined, t)).toBeNull();
    expect(
      formatWorkspaceTotals(
        { workspaceId: "w", chatCount: 0, totalTokens: 0, costUsd: 0 },
        t,
      ),
    ).toBeNull();
  });
});

describe("useWorkspaceUsageTotals", () => {
  const fetchTotals = vi.mocked(getWorkspaceUsageTotals);
  let seen: (WorkspaceUsageTotals | null)[] = [];

  function workspace(agentStatus: Workspace["agent_status"]): Workspace {
    return {
      id: "w1",
      repository_id: "r1",
      name: "ws",
      branch_name: "main",
      worktree_path: null,
      status: "Active",
      agent_status: agentStatus,
      status_line: "",
      created_at: "2026-01-01T00:00:00Z",
      sort_order: 0,
      input_values: null,
      remote_connection_id: null,
    };
  }

  function Probe({ workspaceId }: { workspaceId: string }) {
    seen.push(useWorkspaceUsageTotals(workspaceId));
    return null;
  }

  const totals = { workspaceId: "w1", chatCount: 2, totalTokens: 10, costUsd: 0.5 };

  beforeEach(() => {
    seen = [];
    fetchTotals.mockReset();
    fetchTotals.mockResolvedValue({ w1: totals });
  });

  afterEach(async () => {
    await cleanupUi();
  });

  it("loads totals for a workspace selected while its agent is running", async () => {
    useAppStore.setState({ workspaces: [workspace("Running")] });
    await renderUi(createElement(Probe, { workspaceId: "w1" }));
    expect(fetchTotals).toHaveBeenCalledTimes(1);
    expect(fetchTotals).toHaveBeenCalledWith(["w1"]);
    expect(seen.at(-1)).toEqual(totals);
  });

  it("skips the refetch when a turn starts and refetches when it ends", async () => {
    useAppStore.setState({ workspaces: [workspace("Idle")] });
    await renderUi(createElement(Probe, { workspaceId: "w1" }));
    expect(fetchTotals).toHaveBeenCalledTimes(1);

    await actUi(() => useAppStore.setState({ workspaces: [workspace("Running")] }));
    expect(fetchTotals).toHaveBeenCalledTimes(1);
    expect(seen.at(-1)).toEqual(totals);

    await actUi(() => useAppStore.setState({ workspaces: [workspace("Idle")] }));
    expect(fetchTotals).toHaveBeenCalledTimes(2);
  });
});
