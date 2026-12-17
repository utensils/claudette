// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import type { Workspace } from "../../types/workspace";
import type { ScheduledTask } from "../../services/tauri";
import { cleanupUi, renderUi } from "../ui/test-render";
import { WorkspaceCard } from "./WorkspaceCard";

function makeWorkspace(overrides: Partial<Workspace> = {}): Workspace {
  return {
    id: "a",
    repository_id: "r1",
    name: "nightly-triage",
    branch_name: "main",
    worktree_path: null,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
    ...overrides,
  };
}

const task = {
  id: "t1",
  workspace_id: "a",
  enabled: true,
  create_new_workspace: false,
  name: "Triage new issues",
  prompt: "triage",
  human_schedule: "Weekdays at 09:00",
  cron_expr: "0 9 * * 1-5",
  next_fire_at: new Date(Date.now() + 2 * 3_600_000).toISOString(),
} as unknown as ScheduledTask;

function card(status: "waiting" | "sleeping" | "idle") {
  return (
    <WorkspaceCard
      workspaceId="a"
      status={status}
      showRepo={false}
      cost={undefined}
      costTitle=""
      registry={[]}
      onOpen={vi.fn()}
    />
  );
}

beforeEach(() => {
  useAppStore.setState({
    workspaces: [makeWorkspace()],
    repositories: [],
    scheduledTasks: [task],
  });
});

afterEach(cleanupUi);

describe("WorkspaceCard next run", () => {
  it("shows the next run, the task and its schedule on a waiting card", async () => {
    const { container } = await renderUi(card("waiting"));
    const text = container.textContent ?? "";
    expect(text).toMatch(/Next run /);
    expect(text).toContain("Triage new issues");
    expect(text).toContain("Weekdays at 09:00");
  });

  it("says Wakes on a sleeping card with a schedule", async () => {
    const { container } = await renderUi(card("sleeping"));
    expect(container.textContent).toMatch(/Wakes /);
    expect(container.textContent).not.toMatch(/Next run /);
  });

  it("shows nothing extra on an idle card", async () => {
    const { container } = await renderUi(card("idle"));
    expect(container.textContent).not.toContain("Triage new issues");
  });
});
