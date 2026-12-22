import { describe, expect, it } from "vitest";
import type { ScmSummary } from "../../types/plugin";
import type { Repository } from "../../types";
import type { FactoryTask } from "../../types/factory";
import {
  computeStatusVisibleWorkspaces,
  STATUS_BUCKET_ORDER,
} from "../../utils/sidebarJumpTargets";
import type { SidebarGroup, SidebarView } from "../../utils/sidebarView";
import {
  activeRunForTask,
  buildSidebarNodeGroups,
  buildSidebarTree,
  buildStatusNodeBuckets,
  childRunIsRunning,
  collapsedFactoryChildIds,
  computeStatusVisibleRows,
  dragOrderedWorkspaces,
  factoryRollup,
  nodeGroupJumpWorkspaces,
  nodeWorkspaces,
  resolveJumpTarget,
  topLevelWorkspaces,
  type JumpState,
  type SidebarNode,
} from "./sidebarTree";
import { makeFactory, makeRun, makeTask, makeWorkspace } from "./sidebarTreeFixtures";

const none = () => false;

function tasks(...list: FactoryTask[]): Record<string, FactoryTask[]> {
  const out: Record<string, FactoryTask[]> = {};
  for (const t of list) (out[t.factory_id] ??= []).push(t);
  return out;
}

function ids(nodes: readonly SidebarNode[]): string[] {
  return nodes.map((n) => (n.kind === "factory" ? `F:${n.lead.id}` : n.workspace.id));
}

function childIds(node: SidebarNode): string[] {
  return node.kind === "factory" ? node.children.map((c) => c.workspace.id) : [];
}

function summary(prState: ScmSummary["prState"]): ScmSummary {
  return { hasPr: true, prState, ciState: null, lastUpdated: 0 };
}

describe("buildSidebarTree", () => {
  it("returns the flat list unchanged when there are no factories", () => {
    const list = [makeWorkspace("a"), makeWorkspace("b"), makeWorkspace("c")];
    const nodes = buildSidebarTree(list, [], {});
    expect(nodes.every((n) => n.kind === "workspace")).toBe(true);
    expect(topLevelWorkspaces(nodes)).toEqual(list);
    expect(nodes.flatMap(nodeWorkspaces)).toEqual(list);
  });

  it("nests workers under their lead and keeps the lead's position", () => {
    const list = [
      makeWorkspace("plain-1"),
      makeWorkspace("lead"),
      makeWorkspace("w1"),
      makeWorkspace("w2"),
      makeWorkspace("plain-2"),
    ];
    const f = makeFactory("f1", "lead");
    const nodes = buildSidebarTree(list, [f], tasks(
      makeTask("t1", "f1", "w1"),
      makeTask("t2", "f1", "w2"),
    ));
    expect(ids(nodes)).toEqual(["plain-1", "F:lead", "plain-2"]);
    expect(childIds(nodes[1])).toEqual(["w1", "w2"]);
  });

  it("takes membership from the stored relation, not from names", () => {
    const list = [
      makeWorkspace("lead", { name: "Lead" }),
      makeWorkspace("looks-like-worker", { name: "Factory f1/Task t1" }),
      makeWorkspace("real-worker", { name: "unrelated" }),
    ];
    const nodes = buildSidebarTree(list, [makeFactory("f1", "lead")], tasks(
      makeTask("t1", "f1", "real-worker"),
    ));
    expect(ids(nodes)).toEqual(["F:lead", "looks-like-worker"]);
    expect(childIds(nodes[0])).toEqual(["real-worker"]);
  });

  it("nests archived workers like any other, so none is unreachable", () => {
    // The sidebar only passes archived rows when "Show archived" is on.
    const list = [
      makeWorkspace("lead"),
      makeWorkspace("live"),
      makeWorkspace("gone", { status: "Archived" }),
    ];
    const nodes = buildSidebarTree(list, [makeFactory("f1", "lead")], tasks(
      makeTask("t1", "f1", "live"),
      makeTask("t2", "f1", "gone", { sort_order: 1 }),
    ));
    expect(ids(nodes)).toEqual(["F:lead"]);
    expect(childIds(nodes[0])).toEqual(["live", "gone"]);
    // With the archived row filtered out of the input, it is simply absent.
    const hidden = buildSidebarTree(list.slice(0, 2), [makeFactory("f1", "lead")], tasks(
      makeTask("t1", "f1", "live"),
      makeTask("t2", "f1", "gone", { sort_order: 1 }),
    ));
    expect(childIds(hidden[0])).toEqual(["live"]);
  });

  it("renders a worker whose factory is missing as a plain workspace", () => {
    const list = [makeWorkspace("w1"), makeWorkspace("other")];
    // Task belongs to a factory the store does not know.
    const nodes = buildSidebarTree(list, [], tasks(makeTask("t1", "ghost", "w1")));
    expect(ids(nodes)).toEqual(["w1", "other"]);
    // The factory is known but its lead is not in the visible list.
    const nodes2 = buildSidebarTree(list, [makeFactory("f1", "lead-elsewhere")], tasks(
      makeTask("t1", "f1", "w1"),
    ));
    expect(ids(nodes2)).toEqual(["w1", "other"]);
  });

  it("renders a factory with no workers as a group with no children", () => {
    const nodes = buildSidebarTree([makeWorkspace("lead")], [makeFactory("f1", "lead")], {});
    expect(ids(nodes)).toEqual(["F:lead"]);
    expect(childIds(nodes[0])).toEqual([]);
  });

  it("never nests a lead under another factory or a workspace under two", () => {
    const list = [makeWorkspace("lead-a"), makeWorkspace("lead-b"), makeWorkspace("w")];
    const nodes = buildSidebarTree(
      list,
      [makeFactory("fa", "lead-a"), makeFactory("fb", "lead-b")],
      tasks(
        makeTask("t1", "fa", "lead-b"),
        makeTask("t2", "fa", "w"),
        makeTask("t3", "fb", "w"),
        makeTask("t4", "fa", "lead-a"),
      ),
    );
    expect(ids(nodes)).toEqual(["F:lead-a", "F:lead-b"]);
    expect(childIds(nodes[0])).toEqual(["w"]);
    expect(childIds(nodes[1])).toEqual([]);
  });

  it("orders children by task stage, then sort_order, then creation", () => {
    const list = [
      makeWorkspace("lead"),
      makeWorkspace("done"),
      makeWorkspace("review"),
      makeWorkspace("flight-2"),
      makeWorkspace("flight-1"),
      makeWorkspace("backlog"),
      makeWorkspace("tie-b"),
      makeWorkspace("tie-a"),
    ];
    const nodes = buildSidebarTree(list, [makeFactory("f1", "lead")], tasks(
      makeTask("t-done", "f1", "done", { stage: "done" }),
      makeTask("t-review", "f1", "review", { stage: "in_review" }),
      makeTask("t-f2", "f1", "flight-2", { stage: "in_flight", sort_order: 2 }),
      makeTask("t-f1", "f1", "flight-1", { stage: "in_flight", sort_order: 1 }),
      makeTask("t-backlog", "f1", "backlog", { stage: "backlog" }),
      makeTask("t-tie-b", "f1", "tie-b", { stage: "awaiting_approval", created_at: "2026-11-25T02:00:00Z" }),
      makeTask("t-tie-a", "f1", "tie-a", { stage: "awaiting_approval", created_at: "2026-11-25T01:00:00Z" }),
    ));
    expect(childIds(nodes[0])).toEqual([
      "backlog",
      "flight-1",
      "flight-2",
      "review",
      "tie-a",
      "tie-b",
      "done",
    ]);
  });
});

describe("factoryRollup", () => {
  const list = [
    makeWorkspace("lead", { agent_status: "Idle" }),
    makeWorkspace("w1", { agent_status: "Running" }),
    makeWorkspace("w2", { agent_status: "Compacting" }),
    makeWorkspace("w3", { agent_status: "Idle" }),
  ];
  const node = () =>
    buildSidebarTree(list, [makeFactory("f1", "lead")], tasks(
      makeTask("t1", "f1", "w1"),
      makeTask("t2", "f1", "w2", { sort_order: 1 }),
      makeTask("t3", "f1", "w3", { sort_order: 2 }),
    ))[0] as Extract<SidebarNode, { kind: "factory" }>;

  it("counts running and attention over the lead and the children", () => {
    const r = factoryRollup(node(), (id) => id === "w3" || id === "lead");
    expect(r).toMatchObject({ running: 2, attention: 2, total: 4 });
  });

  it("counts a child as running when its factory run is running, whatever its agent_status says", () => {
    const runs = [
      makeRun("r3", "f1", "t3", { status: "running" }),
      makeRun("r1", "f1", "t1", { status: "queued" }),
    ];
    // w3 is Idle in the store, but the factory's run for t3 is working.
    expect(factoryRollup(node(), none, none, runs).running).toBe(3);
    expect(factoryRollup(node(), none, none, [makeRun("r3", "f1", "t3", { status: "completed" })]).running).toBe(2);
    expect(childRunIsRunning(runs, "t3")).toBe(true);
    expect(childRunIsRunning(runs, "t2")).toBe(false);
  });

  it("counts unread completions and points at the first one, children first", () => {
    const r = factoryRollup(node(), none, (ws) => ws.id === "w3" || ws.id === "lead");
    expect(r.unread).toBe(2);
    expect(r.firstUnread?.id).toBe("w3");
    expect(factoryRollup(node(), none).firstUnread).toBeNull();
  });

  it("points at the first child needing attention, else the lead", () => {
    expect(factoryRollup(node(), (id) => id === "w3" || id === "w2").firstAttention?.id).toBe("w2");
    expect(factoryRollup(node(), (id) => id === "lead").firstAttention?.id).toBe("lead");
    expect(factoryRollup(node(), none).firstAttention).toBeNull();
  });
});

describe("activeRunForTask", () => {
  it("picks the newest queued, running or waiting run for the task", () => {
    const runs = [
      makeRun("old", "f1", "t1", { status: "running", created_at: "2026-11-25T01:00:00Z" }),
      makeRun("new", "f1", "t1", { status: "needs_attention", created_at: "2026-11-25T02:00:00Z" }),
      makeRun("done", "f1", "t1", { status: "completed", created_at: "2026-11-25T03:00:00Z" }),
      makeRun("other", "f1", "t2", { status: "running", created_at: "2026-11-25T04:00:00Z" }),
    ];
    expect(activeRunForTask(runs, "t1")?.id).toBe("new");
    expect(activeRunForTask(runs, "t3")).toBeNull();
    expect(activeRunForTask(undefined, "t1")).toBeNull();
  });
});

describe("status buckets", () => {
  it("matches the plain buckets when there are no factories", () => {
    const list = [makeWorkspace("a"), makeWorkspace("b"), makeWorkspace("c")];
    const scm = { b: summary("merged"), c: summary("draft") };
    const buckets = buildStatusNodeBuckets(buildSidebarTree(list, [], {}), scm, none);
    expect(ids(buckets.get("in-progress")!)).toEqual(["a"]);
    expect(ids(buckets.get("merged")!)).toEqual(["b"]);
    expect(ids(buckets.get("draft")!)).toEqual(["c"]);
  });

  const setup = () => {
    const list = [
      makeWorkspace("lead", { agent_status: "Idle" }),
      makeWorkspace("w1", { agent_status: "Idle" }),
      makeWorkspace("w2", { agent_status: "Running" }),
    ];
    const nodes = buildSidebarTree(list, [makeFactory("f1", "lead")], tasks(
      makeTask("t1", "f1", "w1"),
      makeTask("t2", "f1", "w2", { sort_order: 1 }),
    ));
    return nodes;
  };

  it("keeps a factory in one bucket, the one of its most urgent member", () => {
    // Lead is in review, a worker is running with no PR: running beats idle.
    const scm = { lead: summary("open") };
    const buckets = buildStatusNodeBuckets(setup(), scm, none);
    expect(ids(buckets.get("in-progress")!)).toEqual(["F:lead"]);
    expect(buckets.get("in-review")).toEqual([]);
    expect(childIds(buckets.get("in-progress")![0])).toEqual(["w1", "w2"]);
  });

  it("lets attention beat running", () => {
    const scm = { lead: summary("open"), w2: summary("draft") };
    const buckets = buildStatusNodeBuckets(setup(), scm, (id) => id === "lead");
    expect(ids(buckets.get("in-review")!)).toEqual(["F:lead"]);
    expect(buckets.get("draft")).toEqual([]);
  });

  it("breaks ties with the existing bucket order", () => {
    // Both workers idle (equal urgency): merged comes before in-progress.
    const list = [
      makeWorkspace("lead", { agent_status: "Stopped" }),
      makeWorkspace("w1", { agent_status: "Idle" }),
      makeWorkspace("w2", { agent_status: "Idle" }),
    ];
    const nodes = buildSidebarTree(list, [makeFactory("f1", "lead")], tasks(
      makeTask("t1", "f1", "w1"),
      makeTask("t2", "f1", "w2"),
    ));
    const scm = { w1: summary("closed"), w2: summary("merged") };
    const buckets = buildStatusNodeBuckets(nodes, scm, none);
    expect(STATUS_BUCKET_ORDER.indexOf("merged")).toBeLessThan(STATUS_BUCKET_ORDER.indexOf("closed"));
    expect(ids(buckets.get("merged")!)).toEqual(["F:lead"]);
  });
});

describe("computeStatusVisibleRows", () => {
  const list = [
    makeWorkspace("lead"),
    makeWorkspace("w1"),
    makeWorkspace("w2"),
    makeWorkspace("plain"),
  ];
  const factories = [makeFactory("f1", "lead")];
  const byFactory = tasks(makeTask("t1", "f1", "w1"), makeTask("t2", "f1", "w2", { sort_order: 1 }));
  const rows = (factoryExpanded: Record<string, boolean>, collapsed: Record<string, boolean> = {}) =>
    computeStatusVisibleRows(list, {}, collapsed, {
      factories,
      tasksByFactory: byFactory,
      factoryExpanded,
      needsAttention: none,
    }).map((w) => w.id);

  it("skips the children of a collapsed factory", () => {
    expect(rows({})).toEqual(["lead", "plain"]);
  });

  it("lists lead then children once the factory is expanded", () => {
    expect(rows({ f1: true })).toEqual(["lead", "w1", "w2", "plain"]);
  });

  it("still skips workspaces inside a collapsed bucket", () => {
    expect(rows({ f1: true }, { "status:in-progress": true })).toEqual([]);
  });

  it("equals the plain computation when there are no factories", () => {
    const plain = [makeWorkspace("a"), makeWorkspace("b"), makeWorkspace("c")];
    const scm = { b: summary("merged") };
    expect(
      computeStatusVisibleRows(plain, scm, {}, {
        factories: [],
        tasksByFactory: {},
        factoryExpanded: {},
        needsAttention: none,
      }),
    ).toEqual(computeStatusVisibleWorkspaces(plain, scm, {}));
  });
});

describe("collapsedFactoryChildIds", () => {
  it("lists workers only while their factory is collapsed", () => {
    const list = [makeWorkspace("lead"), makeWorkspace("w1"), makeWorkspace("plain")];
    const factories = [makeFactory("f1", "lead")];
    const byFactory = tasks(makeTask("t1", "f1", "w1"));
    expect([...collapsedFactoryChildIds(list, factories, byFactory, {})]).toEqual(["w1"]);
    expect(collapsedFactoryChildIds(list, factories, byFactory, { f1: true }).size).toBe(0);
    expect(collapsedFactoryChildIds(list, [], {}, {}).size).toBe(0);
  });
});

describe("dragOrderedWorkspaces", () => {
  const repos = [{ id: "repo-1", remote_connection_id: null } as unknown as Repository];
  const list = [
    makeWorkspace("a", { sort_order: 0 }),
    makeWorkspace("lead", { sort_order: 1 }),
    makeWorkspace("w1", { sort_order: 2 }),
    makeWorkspace("b", { sort_order: 3 }),
  ];

  it("lists plain workspaces and leads, never workers", () => {
    const out = dragOrderedWorkspaces(repos, list, {}, { "repo-1": "manual" }, [makeFactory("f1", "lead")], tasks(
      makeTask("t1", "f1", "w1"),
    ));
    expect(out.map((w) => w.id)).toEqual(["a", "lead", "b"]);
  });

  it("is the plain manual order when there are no factories", () => {
    const out = dragOrderedWorkspaces(repos, list, {}, { "repo-1": "manual" }, [], {});
    expect(out.map((w) => w.id)).toEqual(["a", "lead", "w1", "b"]);
  });

  it("orders a factory by its lead's sort_order", () => {
    const moved = list.map((w) => (w.id === "lead" ? { ...w, sort_order: 9 } : w));
    const out = dragOrderedWorkspaces(repos, moved, {}, { "repo-1": "manual" }, [makeFactory("f1", "lead")], tasks(
      makeTask("t1", "f1", "w1"),
    ));
    expect(out.map((w) => w.id)).toEqual(["a", "b", "lead"]);
  });
});

describe("resolveJumpTarget", () => {
  const repos = [
    { id: "repo-1", remote_connection_id: null },
    { id: "repo-2", remote_connection_id: null },
  ] as unknown as Repository[];
  const base = (over: Partial<JumpState> = {}): JumpState => ({
    sidebarGroupBy: "project",
    sidebarSortBy: "manual",
    sidebarShowArchived: false,
    sidebarHideSleeping: false,
    sidebarHideBaseBranch: false,
    sidebarRepoFilter: "all",
    defaultBranches: {},
    manualWorkspaceOrderByRepo: {},
    workspaces: [
      makeWorkspace("w1", { repository_id: "repo-1" }),
      makeWorkspace("lead", { repository_id: "repo-1" }),
      makeWorkspace("plain", { repository_id: "repo-1" }),
    ],
    repositories: repos,
    scmSummary: {},
    statusGroupCollapsed: {},
    sessionsByWorkspace: {},
    unreadCompletions: new Set(),
    lastMessages: {},
    factories: [makeFactory("f1", "lead")],
    tasksByFactory: tasks(makeTask("t1", "f1", "w1")),
    factoryExpanded: {},
    ...over,
  });

  it("project mode skips a worker hidden in a collapsed factory", () => {
    expect(resolveJumpTarget(base(), 0)).toEqual({ kind: "workspace", id: "lead" });
  });

  it("project mode may land on a worker once its factory is expanded", () => {
    expect(resolveJumpTarget(base({ factoryExpanded: { f1: true } }), 0)).toEqual({
      kind: "workspace",
      id: "w1",
    });
  });

  it("project mode opens an empty project and ignores an index past the repos", () => {
    expect(resolveJumpTarget(base(), 1)).toEqual({ kind: "repository", id: "repo-2" });
    expect(resolveJumpTarget(base(), 2)).toBeNull();
  });

  it("pr mode jumps over the children of a collapsed factory", () => {
    const state = base({ sidebarGroupBy: "pr" });
    expect(resolveJumpTarget(state, 0)).toEqual({ kind: "workspace", id: "lead" });
    expect(resolveJumpTarget(state, 1)).toEqual({ kind: "workspace", id: "plain" });
    expect(resolveJumpTarget(state, 2)).toBeNull();
  });

  it("pr mode counts the children once the factory is expanded", () => {
    const state = base({ sidebarGroupBy: "pr", factoryExpanded: { f1: true } });
    expect(resolveJumpTarget(state, 1)).toEqual({ kind: "workspace", id: "w1" });
    expect(resolveJumpTarget(state, 2)).toEqual({ kind: "workspace", id: "plain" });
  });
});

describe("buildSidebarNodeGroups", () => {
  const lead = makeWorkspace("lead");
  const w1 = makeWorkspace("w1", { agent_status: "Running" });
  const plain = makeWorkspace("plain");
  const factories = [makeFactory("f1", "lead")];
  const byFactory = tasks(makeTask("t1", "f1", "w1"));
  const group = (key: string, kind: SidebarGroup["kind"], workspaces: SidebarGroup["workspaces"]): SidebarGroup => ({
    key,
    kind,
    id: key,
    workspaces,
  });
  const view = (groups: SidebarGroup[]): SidebarView => ({ groups, displayedRepos: [], jumpWorkspaces: [] });
  const inputs = { factories, tasksByFactory: byFactory, scmSummary: { lead: summary("merged") }, needsAttention: none };
  const shape = (groups: ReturnType<typeof buildSidebarNodeGroups>) =>
    groups.map((g) => [g.group.key, ids(g.nodes), g.workspaces.map((w) => w.id)]);

  it("by PR keeps a factory whole, in its most urgent member's bucket", () => {
    const out = buildSidebarNodeGroups(
      view([group("status:in-progress", "pr", [w1, plain]), group("status:merged", "pr", [lead])]),
      "pr",
      inputs,
    );
    // The running worker pulls the factory into its bucket; the emptied
    // merged bucket is dropped, as the view drops empty buckets.
    expect(shape(out)).toEqual([["status:in-progress", ["F:lead", "plain"], ["lead", "w1", "plain"]]]);
  });

  it("by agent state puts a factory in the first group any member is in", () => {
    const out = buildSidebarNodeGroups(
      view([group("agent:running", "agent", [w1]), group("agent:idle", "agent", [plain, lead])]),
      "agent",
      inputs,
    );
    expect(shape(out)).toEqual([
      ["agent:running", ["F:lead"], ["lead", "w1"]],
      ["agent:idle", ["plain"], ["plain"]],
    ]);
  });

  it("by project nests per group and keeps empty projects", () => {
    const out = buildSidebarNodeGroups(
      view([group("repo-1", "project", [plain, lead, w1]), group("repo-2", "project", [])]),
      "project",
      inputs,
    );
    expect(shape(out)).toEqual([
      ["repo-1", ["plain", "F:lead"], ["plain", "lead", "w1"]],
      ["repo-2", [], []],
    ]);
  });

  it("jumps over collapsed groups and collapsed factories' workers", () => {
    const groups = buildSidebarNodeGroups(
      view([group("agent:running", "agent", [w1]), group("agent:idle", "agent", [plain, lead])]),
      "agent",
      inputs,
    );
    const jump = (collapsed: Record<string, boolean>, expanded: Record<string, boolean>) =>
      nodeGroupJumpWorkspaces(groups, "agent", collapsed, expanded).map((w) => w.id);
    expect(jump({}, {})).toEqual(["lead", "plain"]);
    expect(jump({}, { f1: true })).toEqual(["lead", "w1", "plain"]);
    expect(jump({ "agent:running": true }, { f1: true })).toEqual(["plain"]);
    expect(nodeGroupJumpWorkspaces(groups, "project", {}, {})).toEqual([]);
  });
});
