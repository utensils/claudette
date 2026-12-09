// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// Each render of a (mocked, unmemoized) row records the `actions` object
// Sidebar handed it, so the test can compare identities across renders.
const seen = vi.hoisted(() => ({ actions: [] as unknown[] }));

vi.mock("./WorkspaceRow", () => ({
  WorkspaceRow: (props: { workspaceId: string; actions: unknown }) => {
    seen.actions.push(props.actions);
    return <div data-row={props.workspaceId} />;
  },
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn() }));
vi.mock("./SchedulerButton", () => ({ SchedulerButton: () => null }));
vi.mock("./HelpMenu", () => ({ HelpMenu: () => null }));
vi.mock("./UsageFooterButton", () => ({ UsageFooterButton: () => null }));
vi.mock("../layout/UpdateBanner", () => ({ UpdateBanner: () => null }));
vi.mock("./RemoteSections", () => ({ RemoteSections: () => null }));
vi.mock("./MyMachines", () => ({ MyMachines: () => null }));

import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import type { Workspace } from "../../types/workspace";
import type { Repository } from "../../types/repository";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { Sidebar } from "./Sidebar";

function makeWorkspace(id: string, overrides: Partial<Workspace> = {}): Workspace {
  return {
    id,
    repository_id: "r1",
    name: `ws-${id}`,
    branch_name: `branch-${id}`,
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

beforeEach(() => {
  seen.actions.length = 0;
  useAppStore.setState({
    repositories: [
      { id: "r1", name: "alpha", path: "/tmp/alpha", icon: null, remote_connection_id: null } as unknown as Repository,
    ],
    workspaces: [makeWorkspace("a"), makeWorkspace("b")],
    selectedWorkspaceId: null,
  });
});

afterEach(async () => {
  await cleanupUi();
});

describe("Sidebar row actions", () => {
  it("hands every row the same actions object across Sidebar re-renders", async () => {
    const { container } = await renderUi(<Sidebar />);
    expect(container.querySelectorAll("[data-row]").length).toBe(2);
    const firstPass = seen.actions.length;
    expect(firstPass).toBeGreaterThan(0);

    // A new workspaces array re-renders Sidebar itself.
    await actUi(() =>
      useAppStore.setState({
        workspaces: [makeWorkspace("a", { agent_status: "Running" }), makeWorkspace("b")],
      }),
    );
    await actUi(() => useAppStore.setState({ selectedWorkspaceId: "b" }));

    expect(seen.actions.length).toBeGreaterThan(firstPass);
    expect(new Set(seen.actions).size).toBe(1);
  });
});
