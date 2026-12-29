import type { ChatSession, Repository } from "../../types";
import type { Factory, FactoryRun, FactoryTask } from "../../types/factory";
import { TASK_STAGES } from "../../types/factory";
import type { ScmSummary } from "../../types/plugin";
import type { Workspace } from "../../types/workspace";
import { isAgentBusy } from "../../utils/agentStatus";
import {
  isManualWorkspaceOrder,
  orderRepoWorkspaces,
  type WorkspaceOrderModeByRepo,
} from "../../utils/workspaceOrdering";
import {
  bucketForWorkspace,
  STATUS_BUCKET_ORDER,
  statusBucketGroupKey,
  type StatusBucketKey,
} from "../../utils/sidebarJumpTargets";
import {
  sidebarViewFromStore,
  type SidebarGroup,
  type SidebarGroupBy,
  type SidebarStoreSnapshot,
  type SidebarView,
} from "../../utils/sidebarView";

/** A worker workspace nested under its factory's lead, with the task that owns it. */
export interface FactoryChild {
  workspace: Workspace;
  task: FactoryTask;
}

export type SidebarNode =
  | { kind: "workspace"; workspace: Workspace }
  | {
      kind: "factory";
      factory: Factory;
      lead: Workspace;
      children: FactoryChild[];
    };

const STAGE_INDEX: ReadonlyMap<string, number> = new Map(
  TASK_STAGES.map((stage, i) => [stage, i]),
);

function compareChildren(a: FactoryChild, b: FactoryChild): number {
  const byStage =
    (STAGE_INDEX.get(a.task.stage) ?? TASK_STAGES.length) -
    (STAGE_INDEX.get(b.task.stage) ?? TASK_STAGES.length);
  if (byStage !== 0) return byStage;
  if (a.task.sort_order !== b.task.sort_order) {
    return a.task.sort_order - b.task.sort_order;
  }
  const byCreated = a.task.created_at.localeCompare(b.task.created_at);
  if (byCreated !== 0) return byCreated;
  return a.task.id.localeCompare(b.task.id);
}

/**
 * Turn the flat workspace list into sidebar rows: plain workspaces, and one
 * factory group per factory whose lead workspace is in the list.
 *
 * `workspaces` is the already filtered and ordered list for one scope (one
 * repo, or everything in status mode); the result keeps that order, with a
 * factory taking its lead's position. Membership comes from the stored
 * relation only: `factory.lead_workspace_id` and `task.workspace_id`, never
 * workspace names.
 *
 * - A worker whose factory or lead is not in `workspaces` renders as a plain
 *   workspace, so a running worker is never hidden by a missing parent.
 * - An archived worker nests like any other: `workspaces` only contains it
 *   when "Show archived" is on, and it must never be unreachable.
 * - A workspace claimed by two tasks nests once, under the first factory.
 */
export function buildSidebarTree(
  workspaces: readonly Workspace[],
  factories: readonly Factory[],
  tasksByFactory: Readonly<Record<string, readonly FactoryTask[]>>,
): SidebarNode[] {
  if (factories.length === 0) {
    return workspaces.map((workspace) => ({ kind: "workspace", workspace }));
  }

  const byId = new Map(workspaces.map((ws) => [ws.id, ws]));
  const factoryByLead = new Map<string, Factory>();
  for (const factory of factories) {
    if (byId.has(factory.lead_workspace_id) && !factoryByLead.has(factory.lead_workspace_id)) {
      factoryByLead.set(factory.lead_workspace_id, factory);
    }
  }

  // Workspaces that leave the top level, with their child entries.
  const claimed = new Set<string>();
  const childrenByFactory = new Map<string, FactoryChild[]>();
  for (const factory of factoryByLead.values()) {
    const children: FactoryChild[] = [];
    for (const task of tasksByFactory[factory.id] ?? []) {
      const ws = task.workspace_id ? byId.get(task.workspace_id) : undefined;
      if (!ws || ws.id === factory.lead_workspace_id) continue;
      if (factoryByLead.has(ws.id) || claimed.has(ws.id)) continue;
      claimed.add(ws.id);
      children.push({ workspace: ws, task });
    }
    children.sort(compareChildren);
    childrenByFactory.set(factory.id, children);
  }

  const nodes: SidebarNode[] = [];
  for (const ws of workspaces) {
    if (claimed.has(ws.id)) continue;
    const factory = factoryByLead.get(ws.id);
    if (factory) {
      nodes.push({
        kind: "factory",
        factory,
        lead: ws,
        children: childrenByFactory.get(factory.id) ?? [],
      });
    } else {
      nodes.push({ kind: "workspace", workspace: ws });
    }
  }
  return nodes;
}

/** Every workspace a node draws: the workspace itself, or lead then children. */
export function nodeWorkspaces(node: SidebarNode): Workspace[] {
  return node.kind === "workspace"
    ? [node.workspace]
    : [node.lead, ...node.children.map((c) => c.workspace)];
}

/** The workspace a node stands for at the top level: itself, or the factory's
 *  lead. Drag reordering and `sort_order` use these only, never the workers. */
export function nodeTopWorkspace(node: SidebarNode): Workspace {
  return node.kind === "workspace" ? node.workspace : node.lead;
}

export function topLevelWorkspaces(nodes: readonly SidebarNode[]): Workspace[] {
  return nodes.map(nodeTopWorkspace);
}

/** True when any of the workspace's chat sessions is waiting on the user. */
export function sessionsNeedAttention(
  sessions: readonly Pick<ChatSession, "needs_attention">[] | undefined,
): boolean {
  return !!sessions?.some((s) => s.needs_attention);
}

export type NeedsAttention = (workspaceId: string) => boolean;

export function needsAttentionFrom(
  sessionsByWorkspace: Readonly<
    Record<string, readonly Pick<ChatSession, "needs_attention">[] | undefined>
  >,
): NeedsAttention {
  return (workspaceId) => sessionsNeedAttention(sessionsByWorkspace[workspaceId]);
}

export interface FactoryRollup {
  /** Members (lead and children) whose agent is running or compacting. */
  running: number;
  /** Members with a session waiting on the user. */
  attention: number;
  /** Lead plus children. */
  total: number;
  /** The child to jump to for attention, else the lead; null when none. */
  firstAttention: Workspace | null;
  /** Members with an unread completion (the row's "done" badge). */
  unread: number;
  /** First member with an unread completion, children first; null when none. */
  firstUnread: Workspace | null;
}

export function factoryRollup(
  node: Extract<SidebarNode, { kind: "factory" }>,
  needsAttention: NeedsAttention,
  isUnread: (ws: Workspace) => boolean = () => false,
  runs?: readonly FactoryRun[],
): FactoryRollup {
  // Children first, in display order; the lead is the fallback.
  const members = [...node.children.map((c) => c.workspace), node.lead];
  const runningChildren = new Set(
    node.children.filter((c) => childRunIsRunning(runs, c.task.id)).map((c) => c.workspace.id),
  );
  return {
    running: members.filter((ws) => isAgentBusy(ws.agent_status) || runningChildren.has(ws.id)).length,
    attention: members.filter((ws) => needsAttention(ws.id)).length,
    total: members.length,
    firstAttention: members.find((ws) => needsAttention(ws.id)) ?? null,
    unread: members.filter(isUnread).length,
    firstUnread: members.find(isUnread) ?? null,
  };
}

/** The run currently doing the task's work: the newest run that is queued,
 *  running or waiting on the user. */
export function activeRunForTask(
  runs: readonly FactoryRun[] | undefined,
  taskId: string,
): FactoryRun | null {
  let best: FactoryRun | null = null;
  for (const run of runs ?? []) {
    if (run.task_id !== taskId) continue;
    if (run.status !== "queued" && run.status !== "running" && run.status !== "needs_attention") {
      continue;
    }
    if (!best || run.created_at > best.created_at) best = run;
  }
  return best;
}

/** Whether the factory says the task's current run is working right now.
 *  A worker's turns are sent by the factory, not from its chat panel, so the
 *  workspace's own `agent_status` can miss them; the run record does not. */
export function childRunIsRunning(runs: readonly FactoryRun[] | undefined, taskId: string): boolean {
  return activeRunForTask(runs, taskId)?.status === "running";
}

/** Urgency of one workspace for status grouping: attention > running > idle > the rest. */
function urgency(ws: Workspace, needsAttention: NeedsAttention): number {
  if (needsAttention(ws.id)) return 3;
  if (isAgentBusy(ws.agent_status)) return 2;
  if (ws.agent_status === "Idle" || ws.agent_status === "IdleWithBackground") return 1;
  return 0;
}

/** The status bucket a node belongs in. A plain workspace uses its own; a
 *  factory uses the bucket of its most urgent member, ties going to the
 *  bucket that comes first in `STATUS_BUCKET_ORDER`. */
export function bucketForNode(
  node: SidebarNode,
  scmSummary: Record<string, ScmSummary>,
  needsAttention: NeedsAttention,
): StatusBucketKey {
  if (node.kind === "workspace") return bucketForWorkspace(node.workspace, scmSummary);
  let best: { rank: number; bucket: StatusBucketKey } | null = null;
  for (const ws of nodeWorkspaces(node)) {
    const rank = urgency(ws, needsAttention);
    const bucket = bucketForWorkspace(ws, scmSummary);
    if (
      !best ||
      rank > best.rank ||
      (rank === best.rank &&
        STATUS_BUCKET_ORDER.indexOf(bucket) < STATUS_BUCKET_ORDER.indexOf(best.bucket))
    ) {
      best = { rank, bucket };
    }
  }
  return best!.bucket;
}

export function buildStatusNodeBuckets(
  nodes: readonly SidebarNode[],
  scmSummary: Record<string, ScmSummary>,
  needsAttention: NeedsAttention,
): Map<StatusBucketKey, SidebarNode[]> {
  const buckets = new Map<StatusBucketKey, SidebarNode[]>();
  for (const key of STATUS_BUCKET_ORDER) buckets.set(key, []);
  for (const node of nodes) {
    buckets.get(bucketForNode(node, scmSummary, needsAttention))!.push(node);
  }
  return buckets;
}

/** Workspaces a node paints, given whether its factory is expanded: the
 *  children of a collapsed factory are not painted. */
export function visibleNodeWorkspaces(
  node: SidebarNode,
  factoryExpanded: Readonly<Record<string, boolean>>,
): Workspace[] {
  if (node.kind === "workspace") return [node.workspace];
  return factoryExpanded[node.factory.id]
    ? nodeWorkspaces(node)
    : [node.lead];
}

export interface SidebarTreeInputs {
  factories: readonly Factory[];
  tasksByFactory: Readonly<Record<string, readonly FactoryTask[]>>;
  factoryExpanded: Readonly<Record<string, boolean>>;
  needsAttention: NeedsAttention;
}

/**
 * The visible workspace order in status mode: the same rows the sidebar
 * paints, top to bottom, skipping collapsed buckets and the children of
 * collapsed factories. Shared by the jump-badge rendering and the `Cmd+N`
 * handler so the number on screen and the jump target cannot disagree. With
 * no factories this equals `computeStatusVisibleWorkspaces`.
 */
export function computeStatusVisibleRows(
  filteredWorkspaces: readonly Workspace[],
  scmSummary: Record<string, ScmSummary>,
  statusGroupCollapsed: Record<string, boolean>,
  inputs: SidebarTreeInputs,
): Workspace[] {
  const nodes = buildSidebarTree(filteredWorkspaces, inputs.factories, inputs.tasksByFactory);
  const buckets = buildStatusNodeBuckets(nodes, scmSummary, inputs.needsAttention);
  const out: Workspace[] = [];
  for (const key of STATUS_BUCKET_ORDER) {
    if (statusGroupCollapsed[statusBucketGroupKey(key)]) continue;
    for (const node of buckets.get(key)!) {
      out.push(...visibleNodeWorkspaces(node, inputs.factoryExpanded));
    }
  }
  return out;
}

/** Ids of worker workspaces hidden inside a collapsed factory. */
export function collapsedFactoryChildIds(
  workspaces: readonly Workspace[],
  factories: readonly Factory[],
  tasksByFactory: Readonly<Record<string, readonly FactoryTask[]>>,
  factoryExpanded: Readonly<Record<string, boolean>>,
): Set<string> {
  const hidden = new Set<string>();
  for (const node of buildSidebarTree(workspaces, factories, tasksByFactory)) {
    if (node.kind !== "factory" || factoryExpanded[node.factory.id]) continue;
    for (const child of node.children) hidden.add(child.workspace.id);
  }
  return hidden;
}

/**
 * The workspaces that take part in drag reordering, in the order the sidebar
 * paints them: per local repo, the plain workspaces and the factory leads. A
 * factory's workers never appear, and a factory drags as one unit by its
 * lead's `sort_order`.
 */
export function dragOrderedWorkspaces(
  repositories: readonly Repository[],
  filteredWorkspaces: readonly Workspace[],
  scmSummary: Record<string, ScmSummary>,
  manualOrderByRepo: WorkspaceOrderModeByRepo,
  factories: readonly Factory[],
  tasksByFactory: Readonly<Record<string, readonly FactoryTask[]>>,
): Workspace[] {
  const localRepos = repositories.filter((r) => !r.remote_connection_id);
  const repoIds = new Set(localRepos.map((r) => r.id));
  const out: Workspace[] = [];
  for (const repo of localRepos) {
    const repoWs = orderRepoWorkspaces(
      filteredWorkspaces.filter((ws) => ws.repository_id === repo.id),
      scmSummary,
      isManualWorkspaceOrder(manualOrderByRepo, repo.id),
    );
    out.push(...topLevelWorkspaces(buildSidebarTree(repoWs, factories, tasksByFactory)));
  }
  // Workspaces whose repo isn't local (filteredWorkspaces already drops
  // remote rows, so this only defends against orphaned rows) keep their
  // relative order at the end so the hook can still hit-test them.
  for (const ws of filteredWorkspaces) {
    if (!repoIds.has(ws.repository_id) && !out.includes(ws)) out.push(ws);
  }
  return out;
}

type FactoryNode = Extract<SidebarNode, { kind: "factory" }>;

/** One group of the sidebar view (`computeSidebarView`) as sidebar rows. */
export interface SidebarNodeGroup {
  group: SidebarGroup;
  nodes: SidebarNode[];
  /** Every workspace the nodes draw: leads and workers included. */
  workspaces: Workspace[];
}

export interface SidebarNodeGroupInputs {
  factories: readonly Factory[];
  tasksByFactory: Readonly<Record<string, readonly FactoryTask[]>>;
  scmSummary: Record<string, ScmSummary>;
  needsAttention: NeedsAttention;
}

function nodeGroup(group: SidebarGroup, nodes: SidebarNode[]): SidebarNodeGroup {
  return { group, nodes, workspaces: nodes.flatMap(nodeWorkspaces) };
}

/**
 * The sidebar view's groups as rows, with each factory nested under its lead.
 *
 * - Grouped by project or not at all, a factory and its workers share a
 *   group, so each group is turned into a tree on its own and keeps every
 *   group, empty projects included.
 * - Grouped by PR or agent state, a factory is one unit: it sits in one
 *   group with all its workers. By PR, that is the bucket of its most urgent
 *   member (`bucketForNode`); by agent state, the first group any member is
 *   in (the groups run most urgent first). It takes its lead's place there,
 *   else its first member's. Groups left with no rows are dropped, as the
 *   view drops empty buckets.
 */
export function buildSidebarNodeGroups(
  view: SidebarView,
  groupBy: SidebarGroupBy,
  inputs: SidebarNodeGroupInputs,
): SidebarNodeGroup[] {
  const { factories, tasksByFactory } = inputs;
  if (groupBy === "project" || groupBy === "none" || factories.length === 0) {
    return view.groups.map((group) =>
      nodeGroup(group, buildSidebarTree(group.workspaces, factories, tasksByFactory)),
    );
  }

  const groupIndexOf = new Map<string, number>();
  view.groups.forEach((g, i) => {
    for (const ws of g.workspaces) groupIndexOf.set(ws.id, i);
  });
  const all = view.groups.flatMap((g) => g.workspaces);
  const factoryNodes = buildSidebarTree(all, factories, tasksByFactory).filter(
    (n): n is FactoryNode => n.kind === "factory",
  );
  const nodeOf = new Map<string, FactoryNode>();
  const targetOf = new Map<FactoryNode, number>();
  for (const node of factoryNodes) {
    const members = nodeWorkspaces(node);
    for (const ws of members) nodeOf.set(ws.id, node);
    let target = -1;
    if (groupBy === "pr") {
      const key = statusBucketGroupKey(
        bucketForNode(node, inputs.scmSummary, inputs.needsAttention),
      );
      target = view.groups.findIndex((g) => g.key === key);
    } else {
      target = Math.min(...members.map((ws) => groupIndexOf.get(ws.id) ?? Infinity));
    }
    // Never lose a factory: fall back to its lead's group.
    if (target < 0 || !Number.isFinite(target)) target = groupIndexOf.get(node.lead.id) ?? 0;
    targetOf.set(node, target);
  }

  const placed = new Set<FactoryNode>();
  const out: SidebarNodeGroup[] = [];
  view.groups.forEach((group, gi) => {
    const nodes: SidebarNode[] = [];
    for (const ws of group.workspaces) {
      const node = nodeOf.get(ws.id);
      if (!node) {
        nodes.push({ kind: "workspace", workspace: ws });
        continue;
      }
      if (targetOf.get(node) !== gi || placed.has(node)) continue;
      // Take the lead's place when the lead is in this group.
      if (ws.id !== node.lead.id && groupIndexOf.get(node.lead.id) === gi) continue;
      placed.add(node);
      nodes.push(node);
    }
    if (nodes.length > 0) out.push(nodeGroup(group, nodes));
  });
  return out;
}

/**
 * The rows `Cmd+1..9` targets when not grouped by project: every row the
 * sidebar paints, top to bottom, skipping collapsed groups and the workers
 * of collapsed factories. Shared by the jump badges and the `Cmd+N` handler.
 */
export function nodeGroupJumpWorkspaces(
  groups: readonly SidebarNodeGroup[],
  groupBy: SidebarGroupBy,
  groupCollapsed: Readonly<Record<string, boolean>>,
  factoryExpanded: Readonly<Record<string, boolean>>,
): Workspace[] {
  if (groupBy === "project") return [];
  return groups.flatMap((g) =>
    groupCollapsed[g.group.key]
      ? []
      : g.nodes.flatMap((n) => visibleNodeWorkspaces(n, factoryExpanded)),
  );
}

/** The store fields `Cmd+N` reads: the sidebar's own, plus the factories. */
export interface JumpState extends SidebarStoreSnapshot {
  factories: readonly Factory[];
  tasksByFactory: Readonly<Record<string, readonly FactoryTask[]>>;
  factoryExpanded: Readonly<Record<string, boolean>>;
}

export type JumpTarget =
  | { kind: "workspace"; id: string }
  | { kind: "repository"; id: string };

/**
 * What `Cmd+N` (index `idx`, zero-based) jumps to, from the same view the
 * sidebar paints (`sidebarViewFromStore`). Grouped by project: the Nth
 * displayed project's first active workspace that is not hidden inside a
 * collapsed factory, else the project itself. Otherwise: the Nth visible
 * row, workers of a collapsed factory excluded.
 */
export function resolveJumpTarget(state: JumpState, idx: number): JumpTarget | null {
  const view = sidebarViewFromStore(state);
  if (state.sidebarGroupBy !== "project") {
    const groups = buildSidebarNodeGroups(view, state.sidebarGroupBy, {
      factories: state.factories,
      tasksByFactory: state.tasksByFactory,
      scmSummary: state.scmSummary,
      needsAttention: needsAttentionFrom(state.sessionsByWorkspace),
    });
    const target = nodeGroupJumpWorkspaces(
      groups,
      state.sidebarGroupBy,
      state.statusGroupCollapsed,
      state.factoryExpanded,
    )[idx];
    return target ? { kind: "workspace", id: target.id } : null;
  }
  const repo = view.displayedRepos[idx];
  if (!repo) return null;
  const hiddenWorkers = collapsedFactoryChildIds(
    state.workspaces,
    state.factories,
    state.tasksByFactory,
    state.factoryExpanded,
  );
  const ws = state.workspaces.find(
    (w) =>
      w.repository_id === repo.id &&
      w.status === "Active" &&
      !hiddenWorkers.has(w.id),
  );
  return ws ? { kind: "workspace", id: ws.id } : { kind: "repository", id: repo.id };
}
