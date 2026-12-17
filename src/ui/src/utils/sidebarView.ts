// Pure helpers behind the sidebar's view menu: grouping, sorting, the
// project filter, and the rows (and jump targets) the sidebar displays.
// No React and no store access; the sidebar, its view menu and the
// Cmd+1..9 handler all read the same functions so they can't disagree.

import type { ChatSession } from "../types";
import type { ScmSummary } from "../types/plugin";
import type { Repository } from "../types/repository";
import type { SubagentRun } from "../types/subagent";
import type { Workspace } from "../types/workspace";
import {
  cardStatus,
  statusBucket,
  type DashboardStatusBucket,
} from "../components/dashboard/dashboardModel";
import { workspaceRowBadge } from "../components/sidebar/workspaceRowState";
import { agentStatusState, type AgentStatusState } from "./agentStatusState";
import type { ScheduledTask } from "../services/tauri";
import { sessionsHaveLiveAgents } from "./liveAgentTasks";
import { nextRunAtByWorkspace } from "./workspaceNextRun";
import {
  baseBranchMap,
  buildStatusBuckets,
  filterSidebarWorkspaces,
  STATUS_BUCKET_ORDER,
  statusBucketGroupKey,
} from "./sidebarJumpTargets";
import {
  isManualWorkspaceOrder,
  orderRepoWorkspaces,
  type WorkspaceOrderModeByRepo,
} from "./workspaceOrdering";

// --- Group by, sort by and the project filter -------------------------

export const SIDEBAR_GROUP_BYS = ["none", "agent", "pr", "project"] as const;
export type SidebarGroupBy = (typeof SIDEBAR_GROUP_BYS)[number];
export const DEFAULT_SIDEBAR_GROUP_BY: SidebarGroupBy = "project";

export const SIDEBAR_SORT_BYS = ["activity", "recent", "name", "manual"] as const;
export type SidebarSortBy = (typeof SIDEBAR_SORT_BYS)[number];
export const DEFAULT_SIDEBAR_SORT_BY: SidebarSortBy = "manual";

/** Every local project, or the ids of the projects to show. Never empty. */
export type SidebarRepoFilter = "all" | readonly string[];

/** The previous release stored "status" (grouped by PR state) and "repo". */
const LEGACY_GROUP_BYS: Record<string, SidebarGroupBy> = {
  status: "pr",
  repo: "project",
};

export function parseSidebarGroupBy(
  value: unknown,
  fallback: SidebarGroupBy = DEFAULT_SIDEBAR_GROUP_BY,
): SidebarGroupBy {
  if (typeof value !== "string") return fallback;
  if ((SIDEBAR_GROUP_BYS as readonly string[]).includes(value)) return value as SidebarGroupBy;
  return LEGACY_GROUP_BYS[value] ?? fallback;
}

export function parseSidebarSortBy(
  value: unknown,
  fallback: SidebarSortBy = DEFAULT_SIDEBAR_SORT_BY,
): SidebarSortBy {
  return typeof value === "string" && (SIDEBAR_SORT_BYS as readonly string[]).includes(value)
    ? (value as SidebarSortBy)
    : fallback;
}

/** An empty or duplicate-laden id list collapses to a clean filter. */
export function normalizeRepoFilter(ids: readonly string[]): SidebarRepoFilter {
  const unique = [...new Set(ids)];
  return unique.length === 0 ? "all" : unique;
}

/**
 * Read a persisted project filter. The previous release stored `"all"` or
 * a single repo id; this one stores `"all"` or a list of ids.
 */
export function parseSidebarRepoFilter(value: unknown): SidebarRepoFilter {
  if (value === "all") return "all";
  if (typeof value === "string") return value ? [value] : "all";
  if (Array.isArray(value)) {
    return normalizeRepoFilter(value.filter((id): id is string => typeof id === "string" && id !== ""));
  }
  return "all";
}

export function isRepoFilterActive(filter: SidebarRepoFilter): filter is readonly string[] {
  return filter !== "all";
}

export function repoFilterIncludes(filter: SidebarRepoFilter, repoId: string): boolean {
  return filter === "all" || filter.includes(repoId);
}

/**
 * Toggle one project in the multi-select. From "all", picking a project
 * narrows to just that project. Removing the last one, or selecting every
 * project, goes back to "all".
 */
export function toggleRepoInFilter(
  filter: SidebarRepoFilter,
  repoId: string,
  allRepoIds: readonly string[],
): SidebarRepoFilter {
  const next =
    filter === "all"
      ? [repoId]
      : filter.includes(repoId)
        ? filter.filter((id) => id !== repoId)
        : [...filter, repoId];
  if (allRepoIds.length > 0 && allRepoIds.every((id) => next.includes(id))) return "all";
  return normalizeRepoFilter(next);
}

export interface SidebarFilterState {
  repoFilter: SidebarRepoFilter;
  showArchived: boolean;
  hideSleeping: boolean;
  hideBaseBranch: boolean;
}

/** How many filters differ from their defaults: the filter button's badge. */
export function activeFilterCount(f: SidebarFilterState): number {
  return (
    (isRepoFilterActive(f.repoFilter) ? 1 : 0) +
    (f.showArchived ? 1 : 0) +
    (f.hideSleeping ? 1 : 0) +
    (f.hideBaseBranch ? 1 : 0)
  );
}

// --- Agent state ------------------------------------------------------

/** The dashboard's status buckets, plus archived rows at the end: an
 *  archived workspace's agent is stopped, but it hasn't failed. */
export type SidebarAgentBucket = DashboardStatusBucket | "archived";

export const AGENT_BUCKET_ORDER: readonly SidebarAgentBucket[] = [
  "needs-you",
  "running",
  "review",
  "failed",
  "idle",
  "archived",
];

export function agentBucketGroupKey(bucket: SidebarAgentBucket): string {
  return `agent:${bucket}`;
}

/** Every collapsible group key the sidebar can persist. */
export const SIDEBAR_GROUP_KEYS: readonly string[] = [
  ...STATUS_BUCKET_ORDER.map(statusBucketGroupKey),
  ...AGENT_BUCKET_ORDER.map(agentBucketGroupKey),
];

/** A workspace's glyph state, with the dashboard card's precedence. */
export function workspaceAgentState(
  ws: Pick<Workspace, "agent_status">,
  sessions: readonly Pick<ChatSession, "needs_attention" | "attention_kind">[] | undefined,
  unreadCompletion: boolean,
  backgroundAgents = false,
  nextRunAt: string | null = null,
): AgentStatusState {
  const badge = workspaceRowBadge(sessions, false, undefined);
  return cardStatus(
    ws.agent_status,
    { question: badge === "ask", plan: badge === "plan" },
    unreadCompletion,
    false,
    backgroundAgents,
    nextRunAt,
  );
}

export function agentBucketForWorkspace(
  ws: Pick<Workspace, "status" | "agent_status">,
  state: AgentStatusState | undefined,
): SidebarAgentBucket {
  if (ws.status === "Archived") return "archived";
  return statusBucket(state ?? agentStatusState({ agentStatus: ws.agent_status }));
}

/** The store fields the activity key reads. */
export interface SidebarActivitySource {
  workspaces: readonly Workspace[];
  sessionsByWorkspace: Record<
    string,
    readonly (Pick<ChatSession, "needs_attention" | "attention_kind"> & Partial<Pick<ChatSession, "id" | "status">>)[] | undefined
  >;
  unreadCompletions: ReadonlySet<string>;
  lastMessages: Record<string, { created_at: string } | undefined>;
  /** Background agents still working, by chat session (`liveAgentTasks`). */
  liveAgentTasks?: Readonly<Record<string, readonly string[]>>;
  /** Host-tracked subagent runs (includes live Codex/ACP workers). */
  subagentRuns?: Readonly<Record<string, readonly SubagentRun[]>>;
  /** Scheduled tasks, for the derived Waiting state (`nextRunAtByWorkspace`). */
  scheduledTasks?: readonly ScheduledTask[];
}

/** Whether the current view needs agent state or last activity at all. */
export function viewNeedsActivity(groupBy: SidebarGroupBy, sortBy: SidebarSortBy): boolean {
  return groupBy === "agent" || sortBy === "activity" || sortBy === "recent";
}

/**
 * Each workspace's agent state and last activity as one string. A
 * primitive selector, so the sidebar re-renders when an ordering input
 * changes and not on every streamed message. Last activity is the
 * dashboard's `lastUsed`: the last message, else the creation time.
 */
export function sidebarActivityKey(s: SidebarActivitySource): string {
  const nextRuns = nextRunAtByWorkspace(s.scheduledTasks ?? [], s.workspaces);
  return s.workspaces
    .map((ws) => {
      const state = workspaceAgentState(
        ws,
        s.sessionsByWorkspace[ws.id],
        s.unreadCompletions.has(ws.id),
        sessionsHaveLiveAgents(
          s.liveAgentTasks,
          s.sessionsByWorkspace[ws.id],
          s.subagentRuns,
        ),
        // A sleeping workspace keeps its place; Waiting only replaces idle.
        ws.sleeping ? null : (nextRuns.get(ws.id) ?? null),
      );
      const lastUsed = s.lastMessages[ws.id]?.created_at ?? ws.created_at;
      return `${ws.id}\t${state}\t${lastUsed}`;
    })
    .join("\n");
}

export interface SidebarActivity {
  states: ReadonlyMap<string, AgentStatusState>;
  lastUsed: ReadonlyMap<string, string>;
}

export const EMPTY_ACTIVITY: SidebarActivity = { states: new Map(), lastUsed: new Map() };

export function parseSidebarActivityKey(key: string): SidebarActivity {
  if (!key) return EMPTY_ACTIVITY;
  const states = new Map<string, AgentStatusState>();
  const lastUsed = new Map<string, string>();
  for (const line of key.split("\n")) {
    const [id, state, used] = line.split("\t");
    states.set(id, state as AgentStatusState);
    lastUsed.set(id, used);
  }
  return { states, lastUsed };
}

/**
 * Whether workspace rows can be dragged to reorder them. Only grouped by
 * project (drag stays within a project) and only in manual order: a drop
 * persists the displayed order as the manual order, so dragging under
 * another sort would overwrite the saved one.
 */
export function isWorkspaceDragEnabled(groupBy: SidebarGroupBy, sortBy: SidebarSortBy): boolean {
  return groupBy === "project" && sortBy === "manual";
}

// --- Displayed rows ---------------------------------------------------

export interface SidebarViewInput {
  /** Already filtered (`filterSidebarWorkspaces`). */
  workspaces: readonly Workspace[];
  /** Every repository, in the sidebar's project order. */
  repositories: readonly Repository[];
  repoFilter: SidebarRepoFilter;
  groupBy: SidebarGroupBy;
  sortBy: SidebarSortBy;
  scmSummary: Record<string, ScmSummary>;
  manualWorkspaceOrderByRepo: WorkspaceOrderModeByRepo;
  activity: SidebarActivity;
  /** Collapsed PR and agent groups (`statusGroupCollapsed`). */
  groupCollapsed: Record<string, boolean>;
}

export type SidebarGroupKind = "project" | "pr" | "agent" | "none";

export interface SidebarGroup {
  /** Collapse key: `status:<bucket>`, `agent:<bucket>`, the repo id, or "all". */
  key: string;
  kind: SidebarGroupKind;
  /** Repo id, PR bucket, agent bucket, or "all". */
  id: string;
  workspaces: Workspace[];
}

export interface SidebarView {
  groups: SidebarGroup[];
  /** Projects shown when grouped by project, in order. */
  displayedRepos: Repository[];
  /** Rows Cmd+1..9 target when not grouped by project: every row in an
   *  expanded group, top to bottom. */
  jumpWorkspaces: Workspace[];
}

/** Local projects that pass the project filter, in sidebar order. */
export function displayedRepositories(
  repositories: readonly Repository[],
  repoFilter: SidebarRepoFilter,
): Repository[] {
  return repositories.filter(
    (r) => !r.remote_connection_id && repoFilterIncludes(repoFilter, r.id),
  );
}

const nameCollator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

/**
 * Manual order across projects: project order, then each project's own
 * order (its drag order once the user has dragged in it, otherwise the
 * SCM auto-order). Exactly what the sidebar shows grouped by project.
 */
function manualAcrossProjects(
  workspaces: readonly Workspace[],
  input: SidebarViewInput,
): Workspace[] {
  const out: Workspace[] = [];
  const placed = new Set<string>();
  for (const repo of input.repositories) {
    const repoWs = workspaces.filter((ws) => ws.repository_id === repo.id);
    if (repoWs.length === 0) continue;
    for (const ws of orderRepoWorkspaces(
      repoWs,
      input.scmSummary,
      isManualWorkspaceOrder(input.manualWorkspaceOrderByRepo, repo.id),
    )) {
      out.push(ws);
      placed.add(ws.id);
    }
  }
  for (const ws of workspaces) if (!placed.has(ws.id)) out.push(ws);
  return out;
}

function activityRank(ws: Workspace, activity: SidebarActivity): number {
  return AGENT_BUCKET_ORDER.indexOf(agentBucketForWorkspace(ws, activity.states.get(ws.id)));
}

function lastUsedOf(ws: Workspace, activity: SidebarActivity): string {
  return activity.lastUsed.get(ws.id) ?? ws.created_at;
}

/**
 * Sort one group's rows. `manualBase` is the group's manual order; the
 * other sorts are stable over it, so ties keep the manual order.
 */
export function sortGroupWorkspaces(
  manualBase: readonly Workspace[],
  sortBy: SidebarSortBy,
  activity: SidebarActivity,
): Workspace[] {
  const out = [...manualBase];
  switch (sortBy) {
    case "manual":
      return out;
    case "recent":
      return out.sort((a, b) => lastUsedOf(b, activity).localeCompare(lastUsedOf(a, activity)));
    case "name":
      return out.sort((a, b) => nameCollator.compare(a.name, b.name));
    case "activity":
      return out.sort(
        (a, b) =>
          activityRank(a, activity) - activityRank(b, activity) ||
          lastUsedOf(b, activity).localeCompare(lastUsedOf(a, activity)),
      );
  }
}

/**
 * The groups and rows the sidebar displays, and the rows Cmd+1..9 jump to.
 *
 * - `project`: one group per displayed project, empty ones included.
 *   Manual is each project's own order.
 * - `pr`: PR-state buckets in STATUS_BUCKET_ORDER, empty ones dropped.
 *   Manual keeps the order rows arrive in, as the previous release did.
 * - `agent`: agent-state buckets in AGENT_BUCKET_ORDER, empty ones dropped.
 * - `none`: one flat group.
 * For `agent` and `none`, manual is project order, then each project's order.
 */
export function computeSidebarView(input: SidebarViewInput): SidebarView {
  const displayedRepos = displayedRepositories(input.repositories, input.repoFilter);
  const groups: SidebarGroup[] = [];
  const sort = (base: readonly Workspace[]) =>
    sortGroupWorkspaces(base, input.sortBy, input.activity);

  switch (input.groupBy) {
    case "project":
      for (const repo of displayedRepos) {
        const base = orderRepoWorkspaces(
          input.workspaces.filter((ws) => ws.repository_id === repo.id),
          input.scmSummary,
          isManualWorkspaceOrder(input.manualWorkspaceOrderByRepo, repo.id),
        );
        groups.push({ key: repo.id, kind: "project", id: repo.id, workspaces: sort(base) });
      }
      break;
    case "pr": {
      const buckets = buildStatusBuckets(input.workspaces, input.scmSummary);
      for (const bucket of STATUS_BUCKET_ORDER) {
        const rows = buckets.get(bucket) ?? [];
        if (rows.length === 0) continue;
        groups.push({ key: statusBucketGroupKey(bucket), kind: "pr", id: bucket, workspaces: sort(rows) });
      }
      break;
    }
    case "agent": {
      const base = manualAcrossProjects(input.workspaces, input);
      for (const bucket of AGENT_BUCKET_ORDER) {
        const rows = base.filter(
          (ws) => agentBucketForWorkspace(ws, input.activity.states.get(ws.id)) === bucket,
        );
        if (rows.length === 0) continue;
        groups.push({ key: agentBucketGroupKey(bucket), kind: "agent", id: bucket, workspaces: sort(rows) });
      }
      break;
    }
    case "none":
      if (input.workspaces.length > 0) {
        groups.push({
          key: "all",
          kind: "none",
          id: "all",
          workspaces: sort(manualAcrossProjects(input.workspaces, input)),
        });
      }
      break;
  }

  const jumpWorkspaces =
    input.groupBy === "project"
      ? []
      : groups.flatMap((g) => (input.groupCollapsed[g.key] ? [] : g.workspaces));

  return { groups, displayedRepos, jumpWorkspaces };
}

/** The store fields the sidebar's displayed rows depend on. */
export interface SidebarStoreSnapshot extends SidebarActivitySource {
  repositories: readonly Repository[];
  sidebarGroupBy: SidebarGroupBy;
  sidebarSortBy: SidebarSortBy;
  sidebarRepoFilter: SidebarRepoFilter;
  sidebarShowArchived: boolean;
  sidebarHideSleeping: boolean;
  sidebarHideBaseBranch: boolean;
  /** Detected default branch per repo, for "Hide base branch". */
  defaultBranches: Record<string, string>;
  scmSummary: Record<string, ScmSummary>;
  manualWorkspaceOrderByRepo: WorkspaceOrderModeByRepo;
  statusGroupCollapsed: Record<string, boolean>;
}

/**
 * The sidebar's view straight from store state, for code outside the
 * sidebar (the Cmd+1..9 handler). The sidebar runs the same steps with
 * memoized, narrowly subscribed inputs.
 */
export function sidebarViewFromStore(s: SidebarStoreSnapshot): SidebarView {
  const workspaces = filterSidebarWorkspaces(s.workspaces, {
    showArchived: s.sidebarShowArchived,
    hideSleeping: s.sidebarHideSleeping,
    repoFilter: s.sidebarRepoFilter,
    hideBaseBranch: s.sidebarHideBaseBranch,
    baseBranchByRepo: baseBranchMap(s.repositories, s.defaultBranches),
  });
  return computeSidebarView({
    workspaces,
    repositories: s.repositories,
    repoFilter: s.sidebarRepoFilter,
    groupBy: s.sidebarGroupBy,
    sortBy: s.sidebarSortBy,
    scmSummary: s.scmSummary,
    manualWorkspaceOrderByRepo: s.manualWorkspaceOrderByRepo,
    activity: viewNeedsActivity(s.sidebarGroupBy, s.sidebarSortBy)
      ? parseSidebarActivityKey(sidebarActivityKey(s))
      : EMPTY_ACTIVITY,
    groupCollapsed: s.statusGroupCollapsed,
  });
}
