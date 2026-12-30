import type { ChatSession, Repository, Workspace } from "../../types";
import type { NeedsYouItem, RunningItem, WorkspaceChurn } from "../../client";
import type { StatusGlyphState } from "../../design";

export type RowKind = "question" | "plan" | "permission" | "running" | "sleeping" | "idle" | "archived";
export type Segment = "active" | "recent" | "archived";

export interface WorkspaceRowData {
  id: string;
  name: string;
  branch: string;
  repositoryId: string;
  worktreePath: string | null;
  kind: RowKind;
  glyph: StatusGlyphState;
  /** What the agent wants (permission) or last did (running), for the one line of state. */
  tool: string | null;
  target: string | null;
  churn: { additions: number; deletions: number } | null;
  /** When the state began (Unix ms), if the host says. */
  since: number | null;
  createdAt: string;
  /** The chat the inbox knows for this workspace: the one waiting or running. */
  chatSessionId: string | null;
  /** Chat sessions with a running agent: what Stop stops. */
  runningSessionIds: string[];
}

export interface RepositoryGroup {
  id: string;
  /** `null` when the host has no such repository. */
  name: string | null;
  rows: WorkspaceRowData[];
}

const GLYPH: Record<RowKind, StatusGlyphState> = {
  question: "needs-you",
  permission: "needs-you",
  plan: "plan",
  running: "running",
  sleeping: "sleeping",
  idle: "idle",
  archived: "sleeping",
};

/**
 * One row per workspace. The host's list says only Active or Archived (its
 * `agent_status` is not live), so what an agent is doing comes from the
 * inbox: a prompt waiting wins over a running agent.
 */
export function buildRows(
  workspaces: readonly Workspace[],
  needsYou: readonly NeedsYouItem[],
  running: readonly RunningItem[],
  churn: ReadonlyMap<string, WorkspaceChurn>,
): WorkspaceRowData[] {
  return workspaces.map((w) => {
    const waiting = needsYou.find((i) => i.workspaceId === w.id);
    const runs = running.filter((r) => r.workspaceId === w.id);
    const archived = w.status === "Archived";
    let kind: RowKind = w.sleeping ? "sleeping" : "idle";
    let tool: string | null = null;
    let target: string | null = null;
    let since: number | null = null;
    let chatSessionId: string | null = null;
    if (archived) {
      kind = "archived";
    } else if (waiting) {
      kind = waiting.kind;
      chatSessionId = waiting.chatSessionId;
      since = waiting.waitingSince;
      if (waiting.kind === "permission") {
        tool = waiting.toolName;
        target = waiting.target === null ? null : clip(waiting.target);
      }
    } else if (runs.length > 0) {
      kind = "running";
      chatSessionId = runs[0].chatSessionId;
      since = runs[0].startedAt;
      tool = runs[0].latestTool;
      target = runs[0].latestTarget;
    }
    const c = churn.get(w.id);
    return {
      id: w.id,
      name: w.name,
      branch: w.branch_name,
      repositoryId: w.repository_id,
      worktreePath: w.worktree_path ?? null,
      kind,
      glyph: GLYPH[kind],
      tool,
      target,
      churn: c && (c.additions > 0 || c.deletions > 0) ? { additions: c.additions, deletions: c.deletions } : null,
      since,
      createdAt: w.created_at ?? "",
      chatSessionId,
      runningSessionIds: archived ? [] : runs.map((r) => r.chatSessionId),
    };
  });
}

/** Active: an agent is running or something waits on you. Recent: everything else not archived. */
export function segmentOf(row: WorkspaceRowData): Segment {
  if (row.kind === "archived") return "archived";
  return row.kind === "idle" || row.kind === "sleeping" ? "recent" : "active";
}

const URGENCY: Record<RowKind, number> = { question: 0, permission: 0, plan: 1, running: 2, idle: 3, sleeping: 3, archived: 4 };

/** Urgent first, then newest. */
function compare(a: WorkspaceRowData, b: WorkspaceRowData): number {
  return URGENCY[a.kind] - URGENCY[b.kind] || b.createdAt.localeCompare(a.createdAt);
}

/** The rows of one segment, grouped by repository in the host's repository order. */
export function groupByRepository(
  rows: readonly WorkspaceRowData[],
  segment: Segment,
  repositories: readonly Repository[],
): RepositoryGroup[] {
  const inSegment = rows.filter((r) => segmentOf(r) === segment).sort(compare);
  const groups: RepositoryGroup[] = [];
  const known = repositories.map((r) => r.id);
  const ids = [...known, ...new Set(inSegment.map((r) => r.repositoryId).filter((id) => !known.includes(id)))];
  for (const id of ids) {
    const mine = inSegment.filter((r) => r.repositoryId === id);
    if (mine.length > 0) groups.push({ id, name: repositories.find((r) => r.id === id)?.name ?? null, rows: mine });
  }
  return groups;
}

/** The chat to open for a workspace: the newest session that is not archived. */
export function pickSession(sessions: readonly ChatSession[]): ChatSession | null {
  const live = sessions.filter((s) => !s.archived);
  return [...live].sort((a, b) => b.created_at.localeCompare(a.created_at))[0] ?? null;
}

/**
 * The branch a pull request from this repository should target: the repository's own base branch, else the
 * host's resolved default with its remote ("origin/main" becomes "main") removed. Null when the host says nothing.
 */
export function baseBranch(
  repositories: readonly Repository[],
  defaults: Record<string, string> | undefined,
  repositoryId: string,
): string | null {
  const repo = repositories.find((r) => r.id === repositoryId);
  if (repo?.base_branch) return repo.base_branch;
  const resolved = defaults?.[repositoryId];
  if (!resolved) return null;
  const prefix = `${repo?.default_remote ?? "origin"}/`;
  return resolved.startsWith(prefix) ? resolved.slice(prefix.length) : resolved;
}

/** A request on one short line: the row only names it, its card shows all of it. */
export function clip(text: string): string {
  const line = text.replace(/\s+/g, " ").trim();
  return line.length > 120 ? `${line.slice(0, 119)}…` : line;
}
