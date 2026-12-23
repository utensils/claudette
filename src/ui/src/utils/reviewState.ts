import type { PullRequest, WorkspaceScmLink } from "../types/plugin";
import type { ChatSession } from "../types/chat";
import type { ReviewChange, ReviewRunState } from "../types/reviewState";
import type { Workspace } from "../types/workspace";

/** The `reviewed_at` of a link in epoch milliseconds. */
export function reviewedAtMs(link: Pick<WorkspaceScmLink, "reviewed_at">): number | null {
  if (!link.reviewed_at) return null;
  const ms = Date.parse(`${link.reviewed_at.replace(" ", "T")}Z`);
  return Number.isNaN(ms) ? null : ms;
}

/**
 * How the last review in a review workspace stands; `null` when the backend
 * is too old to say. Whether it waits for the user while it runs is on its
 * chat session (`needs_attention`), which comes first.
 */
export function reviewProgress(link: WorkspaceScmLink): ReviewRunState | null {
  const { review_run: run, review_head_sha: started, reviewed_sha: reviewed } = link;
  if (run && run.state !== "finished") return run.state;
  if (!started) return run?.state ?? null;
  // Without a run (the app was restarted), or with an older one: a review
  // that was started on a commit it never finished.
  return started === reviewed ? "finished" : "failed";
}

function reviewLinks(
  links: Record<string, WorkspaceScmLink>,
  repoId: string,
  number: number,
): WorkspaceScmLink[] {
  return Object.values(links).filter(
    (l) =>
      l.purpose === "review" &&
      l.kind === "pr" &&
      l.repo_id === repoId &&
      l.number === number,
  );
}

/** The active review workspace of a pull request. There is at most one. */
export function activeReview(
  links: Record<string, WorkspaceScmLink>,
  workspaces: readonly Workspace[],
  repoId: string,
  number: number,
): { workspace: Workspace; link: WorkspaceScmLink } | null {
  for (const link of reviewLinks(links, repoId, number)) {
    const workspace = workspaces.find((w) => w.id === link.workspace_id);
    if (workspace?.status === "Active") return { workspace, link };
  }
  return null;
}

/** The latest finished review of a pull request whose workspace is archived.
 *  An unfinished one never counts, and never hides an older finished one. */
export function lastArchivedReview(
  links: Record<string, WorkspaceScmLink>,
  workspaces: readonly Workspace[],
  repoId: string,
  number: number,
): WorkspaceScmLink | null {
  const archived = new Set(
    workspaces.filter((w) => w.status === "Archived").map((w) => w.id),
  );
  // The backend's times have one-second steps, so ties fall back to the
  // newer workspace.
  const newestFirst = (a: WorkspaceScmLink, b: WorkspaceScmLink) =>
    (reviewedAtMs(b) ?? 0) - (reviewedAtMs(a) ?? 0) ||
    b.created_at.localeCompare(a.created_at) ||
    b.workspace_id.localeCompare(a.workspace_id);
  return (
    reviewLinks(links, repoId, number)
      .filter((l) => l.reviewed_sha && archived.has(l.workspace_id))
      .sort(newestFirst)[0] ?? null
  );
}

/** The active workspace on a pull request's own branch, however it was made,
 *  except a review workspace, whatever branch that is on. Only for a pull
 *  request known to come from this repository: a fork's `main` is not yours,
 *  and an unknown origin counts as a fork. */
export function workspaceOnPrBranch(
  pr: Pick<PullRequest, "branch" | "is_fork">,
  workspaces: readonly Workspace[],
  links: Record<string, WorkspaceScmLink>,
  repoId: string,
): Workspace | null {
  if (pr.is_fork !== false || !pr.branch) return null;
  return (
    workspaces.find(
      (w) =>
        w.repository_id === repoId &&
        w.status === "Active" &&
        w.branch_name === pr.branch &&
        links[w.id]?.purpose !== "review",
    ) ?? null
  );
}

function linkedWorkWorkspace(
  { links, workspaces, repoId }: PrRelationInput,
  number: number,
): Workspace | null {
  const linked = workspaces.filter((w) => {
    const link = links[w.id];
    return (
      w.status === "Active" &&
      link?.kind === "pr" &&
      link.repo_id === repoId &&
      link.number === number &&
      link.purpose !== "review"
    );
  });
  // As `resolveWorkspaceLink`: the newest link wins.
  return (
    linked.sort((a, b) => links[b.id].created_at.localeCompare(links[a.id].created_at))[0] ??
    null
  );
}

function ownReviewAtMs(
  pr: PrRelationInput["pr"],
  currentUser: string | null | undefined,
): { atMs: number | null } | null {
  const login = currentUser?.toLowerCase();
  const own = login && pr.latest_reviews?.find((r) => r.login.toLowerCase() === login);
  if (!own) return null;
  const ms = Date.parse(own.submitted_at ?? "");
  return { atMs: Number.isNaN(ms) ? null : ms };
}

export interface PrRelationInput {
  pr: Pick<PullRequest, "number" | "branch" | "is_fork" | "head_sha" | "latest_reviews">;
  repoId: string;
  workspaces: readonly Workspace[];
  links: Record<string, WorkspaceScmLink>;
  sessionsByWorkspace: Readonly<
    Record<string, readonly Pick<ChatSession, "needs_attention">[] | undefined>
  >;
  /** The answer of `listReviewChanges`, as far as it is there. */
  changes: readonly ReviewChange[];
  /** The user's login on the provider. */
  currentUser?: string | null;
}

/** What the user has to do with a pull request. Every kind with a `workspace`
 *  rules out starting another one. */
export type PrRelation =
  /** The review asks a question, or wants a plan or a post approved. */
  | { kind: "needs_you"; workspace: Workspace; link: WorkspaceScmLink }
  /** `startedAt` is RFC 3339. */
  | { kind: "reviewing"; workspace: Workspace; link: WorkspaceScmLink; startedAt: string | null }
  | { kind: "own_workspace"; workspace: Workspace }
  /** The last review ended before it was done. */
  | {
      kind: "unfinished";
      workspace: Workspace;
      link: WorkspaceScmLink;
      state: "stopped" | "failed";
    }
  /** There is a review workspace, but not how its review stands. */
  | { kind: "review_unknown"; workspace: Workspace; link: WorkspaceScmLink }
  /** `count` is null when the commits can't be counted, or not yet. */
  | { kind: "new_commits"; workspace: Workspace; link: WorkspaceScmLink; count: number | null }
  /** `upToDate` is false when the provider doesn't say what the head is, so
   *  don't claim that nothing is new. */
  | { kind: "reviewed"; workspace: Workspace; link: WorkspaceScmLink; upToDate: boolean }
  /** Reviewed in a workspace that is archived now, or only on the provider
   *  (`link` is null). */
  | { kind: "reviewed_before"; link: WorkspaceScmLink | null; atMs: number | null }
  | { kind: "not_reviewed" };

/**
 * Which one state a pull request's row shows. The order is the rule: a review
 * that is under way comes before your own workspace on the branch, and a pull
 * request with an active review workspace is never `not_reviewed`.
 */
export function pullRequestRelation(input: PrRelationInput): PrRelation {
  const { pr, repoId, workspaces, links, sessionsByWorkspace, changes, currentUser } = input;
  const active = activeReview(links, workspaces, repoId, pr.number);
  const progress = active && reviewProgress(active.link);
  if (active) {
    const asks = sessionsByWorkspace[active.workspace.id]?.some((s) => s.needs_attention);
    if (asks || progress === "waiting") return { kind: "needs_you", ...active };
    if (progress === "running") {
      const startedAt = active.link.review_run?.started_at ?? null;
      return { kind: "reviewing", ...active, startedAt };
    }
  }

  const own =
    workspaceOnPrBranch(pr, workspaces, links, repoId) ?? linkedWorkWorkspace(input, pr.number);
  if (own) return { kind: "own_workspace", workspace: own };

  if (active) {
    // Before the commits: a review that was cut short still carries the
    // commit of the one before it.
    if (progress === "stopped" || progress === "failed") {
      return { kind: "unfinished", ...active, state: progress };
    }
    const reviewed = active.link.reviewed_sha?.toLowerCase();
    if (!reviewed) return { kind: "review_unknown", ...active };
    const head = pr.head_sha?.toLowerCase();
    if (!head || head === reviewed) return { kind: "reviewed", ...active, upToDate: !!head };
    const change = changes.find(
      (c) =>
        c.workspace_id === active.workspace.id &&
        c.reviewed_sha === reviewed &&
        c.head_sha === head,
    );
    const count = change?.status === "counted" ? change.count : null;
    return { kind: "new_commits", ...active, count };
  }

  const link = lastArchivedReview(links, workspaces, repoId, pr.number);
  if (link) return { kind: "reviewed_before", link, atMs: reviewedAtMs(link) };
  const onProvider = ownReviewAtMs(pr, currentUser);
  if (onProvider) return { kind: "reviewed_before", link: null, ...onProvider };
  return { kind: "not_reviewed" };
}
