import type { ScheduledTask } from "../services/tauri";
import { describe, expect, it } from "vitest";
import type { ScmSummary } from "../types/plugin";
import type { Repository } from "../types/repository";
import type { Workspace } from "../types/workspace";
import type { AgentStatusState } from "./agentStatusState";
import { computeStatusVisibleWorkspaces } from "./sidebarJumpTargets";
import {
  activeFilterCount,
  agentBucketForWorkspace,
  computeSidebarView,
  EMPTY_ACTIVITY,
  isWorkspaceDragEnabled,
  parseSidebarActivityKey,
  parseSidebarGroupBy,
  parseSidebarRepoFilter,
  parseSidebarSortBy,
  sidebarActivityKey,
  toggleRepoInFilter,
  workspaceAgentState,
  type SidebarActivity,
  type SidebarViewInput,
} from "./sidebarView";

function workspace(id: string, overrides: Partial<Workspace> = {}): Workspace {
  return {
    id,
    repository_id: "repo-a",
    name: id,
    branch_name: id,
    worktree_path: `/tmp/${id}`,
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

function repo(id: string, overrides: Partial<Repository> = {}): Repository {
  return {
    id,
    path: `/tmp/${id}`,
    name: id,
    path_slug: id,
    icon: null,
    created_at: "2026-01-01T00:00:00Z",
    setup_script: null,
    custom_instructions: null,
    sort_order: 0,
    branch_rename_preferences: null,
    setup_script_auto_run: false,
    archive_script: null,
    archive_script_auto_run: false,
    base_branch: null,
    default_remote: null,
    required_inputs: null,
    path_valid: true,
    remote_connection_id: null,
    ...overrides,
  };
}

function summary(prState: ScmSummary["prState"], hasPr = true): ScmSummary {
  return { hasPr, prState, ciState: null, lastUpdated: 0 };
}

function activity(
  entries: Record<string, { state?: AgentStatusState; lastUsed?: string }>,
): SidebarActivity {
  const states = new Map<string, AgentStatusState>();
  const lastUsed = new Map<string, string>();
  for (const [id, e] of Object.entries(entries)) {
    if (e.state) states.set(id, e.state);
    if (e.lastUsed) lastUsed.set(id, e.lastUsed);
  }
  return { states, lastUsed };
}

function input(overrides: Partial<SidebarViewInput>): SidebarViewInput {
  return {
    workspaces: [],
    repositories: [repo("repo-a"), repo("repo-b")],
    repoFilter: "all",
    groupBy: "project",
    sortBy: "manual",
    scmSummary: {},
    manualWorkspaceOrderByRepo: {},
    activity: EMPTY_ACTIVITY,
    groupCollapsed: {},
    ...overrides,
  };
}

const ids = (rows: readonly { id: string }[]) => rows.map((r) => r.id);

describe("parseSidebarGroupBy", () => {
  it("reads the previous release's values as their new names", () => {
    expect(parseSidebarGroupBy("status")).toBe("pr");
    expect(parseSidebarGroupBy("repo")).toBe("project");
  });

  it("keeps new values and falls back to project otherwise", () => {
    for (const v of ["none", "agent", "pr", "project"]) expect(parseSidebarGroupBy(v)).toBe(v);
    expect(parseSidebarGroupBy("bogus")).toBe("project");
    expect(parseSidebarGroupBy(undefined)).toBe("project");
  });
});

describe("parseSidebarSortBy", () => {
  it("defaults to manual", () => {
    expect(parseSidebarSortBy(undefined)).toBe("manual");
    expect(parseSidebarSortBy("nope")).toBe("manual");
    expect(parseSidebarSortBy("recent")).toBe("recent");
  });
});

describe("parseSidebarRepoFilter", () => {
  it("loads the previous release's single repo id as a one-project list", () => {
    expect(parseSidebarRepoFilter("all")).toBe("all");
    expect(parseSidebarRepoFilter("repo-a")).toEqual(["repo-a"]);
  });

  it("loads a list and treats an empty or invalid one as all", () => {
    expect(parseSidebarRepoFilter(["repo-a", "repo-b", "repo-a"])).toEqual(["repo-a", "repo-b"]);
    expect(parseSidebarRepoFilter([])).toBe("all");
    expect(parseSidebarRepoFilter([1, null])).toBe("all");
    expect(parseSidebarRepoFilter(42)).toBe("all");
  });
});

describe("toggleRepoInFilter", () => {
  const all = ["repo-a", "repo-b", "repo-c"];

  it("narrows from all to the picked project, then adds and removes", () => {
    let f = toggleRepoInFilter("all", "repo-b", all);
    expect(f).toEqual(["repo-b"]);
    f = toggleRepoInFilter(f, "repo-a", all);
    expect(f).toEqual(["repo-b", "repo-a"]);
    f = toggleRepoInFilter(f, "repo-b", all);
    expect(f).toEqual(["repo-a"]);
  });

  it("returns to all when the last project is removed or every project is picked", () => {
    expect(toggleRepoInFilter(["repo-a"], "repo-a", all)).toBe("all");
    expect(toggleRepoInFilter(["repo-a", "repo-b"], "repo-c", all)).toBe("all");
  });

  it("stays all when the only project is ticked", () => {
    expect(toggleRepoInFilter("all", "repo-a", ["repo-a"])).toBe("all");
  });
});

describe("isWorkspaceDragEnabled", () => {
  it("allows drag only grouped by project in manual order", () => {
    expect(isWorkspaceDragEnabled("project", "manual")).toBe(true);
    for (const sort of ["activity", "recent", "name"] as const) {
      expect(isWorkspaceDragEnabled("project", sort)).toBe(false);
    }
    for (const group of ["none", "agent", "pr"] as const) {
      expect(isWorkspaceDragEnabled(group, "manual")).toBe(false);
    }
  });
});

describe("activeFilterCount", () => {
  const defaults = { repoFilter: "all" as const, showArchived: false, hideSleeping: false, hideBaseBranch: false };

  it("is zero at the defaults", () => {
    expect(activeFilterCount(defaults)).toBe(0);
  });

  it("counts each filter that differs from its default", () => {
    expect(activeFilterCount({ ...defaults, repoFilter: ["repo-a", "repo-b"] })).toBe(1);
    expect(
      activeFilterCount({ repoFilter: ["repo-a"], showArchived: true, hideSleeping: true, hideBaseBranch: true }),
    ).toBe(4);
  });
});

describe("agent state", () => {
  it("uses the dashboard card's precedence", () => {
    expect(workspaceAgentState(workspace("w"), [{ needs_attention: true, attention_kind: "Ask" }], false)).toBe(
      "needs-you",
    );
    expect(workspaceAgentState(workspace("w", { agent_status: "Running" }), [], false)).toBe("running");
    expect(workspaceAgentState(workspace("w"), [], true)).toBe("done");
  });

  it("puts archived rows in their own bucket rather than failed", () => {
    const archived = workspace("w", { status: "Archived", agent_status: "Stopped" });
    expect(agentBucketForWorkspace(archived, "stopped")).toBe("archived");
    expect(agentBucketForWorkspace(workspace("x", { agent_status: "Stopped" }), "stopped")).toBe("failed");
  });

  it("reads a workspace with background agents working as running", () => {
    const key = sidebarActivityKey({
      workspaces: [workspace("a"), workspace("b")],
      sessionsByWorkspace: {
        a: [{ id: "s-a", status: "Active", needs_attention: false, attention_kind: null }],
        b: [{ id: "s-b", status: "Archived", needs_attention: false, attention_kind: null }],
      },
      unreadCompletions: new Set(["a"]),
      lastMessages: {},
      liveAgentTasks: { "s-a": ["toolu_1"], "s-b": ["toolu_2"] },
    });
    const parsed = parseSidebarActivityKey(key);
    expect(parsed.states.get("a")).toBe("running");
    // An archived session's agents are not this workspace's live work.
    expect(parsed.states.get("b")).toBe("idle");
  });

  it("reads an idle workspace with an upcoming scheduled run as waiting", () => {
    const task = {
      workspace_id: "a",
      enabled: true,
      create_new_workspace: false,
      next_fire_at: "2026-12-18T09:00:00Z",
    } as ScheduledTask;
    const key = sidebarActivityKey({
      workspaces: [workspace("a"), workspace("b"), workspace("c", { sleeping: true }), workspace("d")],
      sessionsByWorkspace: {},
      unreadCompletions: new Set(["d"]),
      lastMessages: {},
      scheduledTasks: [task, { ...task, workspace_id: "c" }, { ...task, workspace_id: "d" }],
    });
    const parsed = parseSidebarActivityKey(key);
    expect(parsed.states.get("a")).toBe("waiting");
    expect(parsed.states.get("b")).toBe("idle");
    expect(parsed.states.get("c")).toBe("idle");
    expect(parsed.states.get("d")).toBe("done");
  });

  it("round-trips through the primitive activity key", () => {
    const key = sidebarActivityKey({
      workspaces: [workspace("a", { agent_status: "Running" }), workspace("b")],
      sessionsByWorkspace: {},
      unreadCompletions: new Set(["b"]),
      lastMessages: { a: { created_at: "2026-02-01T00:00:00Z" } },
    });
    const parsed = parseSidebarActivityKey(key);
    expect(parsed.states.get("a")).toBe("running");
    expect(parsed.states.get("b")).toBe("done");
    expect(parsed.lastUsed.get("a")).toBe("2026-02-01T00:00:00Z");
    expect(parsed.lastUsed.get("b")).toBe("2026-01-01T00:00:00Z");
    expect(parseSidebarActivityKey("")).toBe(EMPTY_ACTIVITY);
  });
});

describe("computeSidebarView: grouping", () => {
  const a1 = workspace("a1", { repository_id: "repo-a", sort_order: 1 });
  const a2 = workspace("a2", { repository_id: "repo-a", sort_order: 0 });
  const b1 = workspace("b1", { repository_id: "repo-b" });

  it("project: one group per displayed project, empty ones included", () => {
    const view = computeSidebarView(input({ workspaces: [a1, a2] }));
    expect(view.groups.map((g) => g.id)).toEqual(["repo-a", "repo-b"]);
    expect(view.groups[1].workspaces).toEqual([]);
    expect(view.jumpWorkspaces).toEqual([]);
    expect(ids(view.displayedRepos)).toEqual(["repo-a", "repo-b"]);
  });

  it("project: multi-select shows only the picked projects and skips remote ones", () => {
    const view = computeSidebarView(
      input({
        repositories: [repo("repo-a"), repo("repo-b"), repo("repo-c"), repo("remote", { remote_connection_id: "c" })],
        repoFilter: ["repo-c", "repo-a", "remote"],
      }),
    );
    expect(ids(view.displayedRepos)).toEqual(["repo-a", "repo-c"]);
  });

  it("project + manual keeps each project's own order (auto until dragged, then sort_order)", () => {
    const auto = computeSidebarView(input({ workspaces: [a1, a2] }));
    // Never dragged: SCM auto-order, ties by creation then id.
    expect(ids(auto.groups[0].workspaces)).toEqual(["a1", "a2"]);
    const manual = computeSidebarView(
      input({ workspaces: [a1, a2], manualWorkspaceOrderByRepo: { "repo-a": "manual" } }),
    );
    expect(ids(manual.groups[0].workspaces)).toEqual(["a2", "a1"]);
  });

  it("pr + manual keeps the order rows arrive in, as the previous release did", () => {
    const view = computeSidebarView(
      input({
        groupBy: "pr",
        workspaces: [b1, a1, a2],
        scmSummary: { b1: summary("open"), a1: summary("merged"), a2: summary("open") },
      }),
    );
    expect(view.groups.map((g) => g.key)).toEqual(["status:merged", "status:in-review"]);
    expect(ids(view.groups[1].workspaces)).toEqual(["b1", "a2"]);
    expect(ids(view.jumpWorkspaces)).toEqual(["a1", "b1", "a2"]);
  });

  it("agent: needs you, running, to review, failed, idle, then archived", () => {
    const rows = [
      workspace("idle"),
      workspace("arch", { status: "Archived", agent_status: "Stopped" }),
      workspace("fail", { agent_status: "Stopped" }),
      workspace("run", { agent_status: "Running" }),
      workspace("ask"),
      workspace("done"),
    ];
    const view = computeSidebarView(
      input({
        groupBy: "agent",
        workspaces: rows,
        activity: activity({
          idle: { state: "idle" },
          arch: { state: "stopped" },
          fail: { state: "stopped" },
          run: { state: "running" },
          ask: { state: "needs-you" },
          done: { state: "done" },
        }),
      }),
    );
    expect(view.groups.map((g) => g.id)).toEqual([
      "needs-you",
      "running",
      "review",
      "failed",
      "idle",
      "archived",
    ]);
    expect(ids(view.jumpWorkspaces)).toEqual(["ask", "run", "done", "fail", "idle", "arch"]);
  });

  it("none: one flat list in project order", () => {
    const view = computeSidebarView(input({ groupBy: "none", workspaces: [b1, a1] }));
    expect(view.groups).toHaveLength(1);
    expect(ids(view.groups[0].workspaces)).toEqual(["a1", "b1"]);
  });

  it("pr + manual jumps exactly as the previous release's status view did", () => {
    const rows = [b1, a1, a2, workspace("arch", { status: "Archived" })];
    const scm = { b1: summary("open"), a1: summary("merged"), a2: summary(null, false) };
    const collapsed = { "status:in-review": true };
    const view = computeSidebarView(
      input({ groupBy: "pr", workspaces: rows, scmSummary: scm, groupCollapsed: collapsed }),
    );
    expect(ids(view.jumpWorkspaces)).toEqual(ids(computeStatusVisibleWorkspaces(rows, scm, collapsed)));
  });

  it("drops collapsed groups from the jump targets", () => {
    const view = computeSidebarView(
      input({
        groupBy: "pr",
        workspaces: [a1, b1],
        scmSummary: { a1: summary("merged"), b1: summary(null, false) },
        groupCollapsed: { "status:merged": true },
      }),
    );
    expect(ids(view.jumpWorkspaces)).toEqual(["b1"]);
  });
});

describe("computeSidebarView: sorting within groups", () => {
  const rows = [
    workspace("ws-10", { name: "ws 10", agent_status: "Running" }),
    workspace("ws-2", { name: "ws 2" }),
    workspace("Alpha", { name: "alpha" }),
    workspace("ask", { name: "zeta" }),
  ];
  const act = activity({
    "ws-10": { state: "running", lastUsed: "2026-03-01T00:00:00Z" },
    "ws-2": { state: "idle", lastUsed: "2026-05-01T00:00:00Z" },
    Alpha: { state: "idle", lastUsed: "2026-04-01T00:00:00Z" },
    ask: { state: "needs-you", lastUsed: "2026-01-01T00:00:00Z" },
  });

  it("name: case-insensitive with numeric runs", () => {
    const view = computeSidebarView(input({ groupBy: "none", sortBy: "name", workspaces: rows, activity: act }));
    expect(ids(view.groups[0].workspaces)).toEqual(["Alpha", "ws-2", "ws-10", "ask"]);
  });

  it("recent: last activity first", () => {
    const view = computeSidebarView(input({ groupBy: "none", sortBy: "recent", workspaces: rows, activity: act }));
    expect(ids(view.groups[0].workspaces)).toEqual(["ws-2", "Alpha", "ws-10", "ask"]);
  });

  it("activity: needs you, running, then idle, ties most recent first", () => {
    const view = computeSidebarView(input({ groupBy: "none", sortBy: "activity", workspaces: rows, activity: act }));
    expect(ids(view.groups[0].workspaces)).toEqual(["ask", "ws-10", "ws-2", "Alpha"]);
  });

  it("sorts inside each project and the jump order follows the displayed rows", () => {
    const view = computeSidebarView(
      input({ groupBy: "pr", sortBy: "name", workspaces: rows, activity: act }),
    );
    expect(ids(view.jumpWorkspaces)).toEqual(["Alpha", "ws-2", "ws-10", "ask"]);
    const project = computeSidebarView(
      input({ groupBy: "project", sortBy: "recent", workspaces: rows, activity: act }),
    );
    expect(ids(project.groups[0].workspaces)).toEqual(["ws-2", "Alpha", "ws-10", "ask"]);
  });
});
