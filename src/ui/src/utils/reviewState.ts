import type { PullRequest, WorkspaceScmLink } from "../types/plugin";
import type { ReviewRunState } from "../types/reviewState";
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

/** The active workspace on a pull request's own branch, however it was made.
 *  Only for a pull request known to come from this repository: a fork's
 *  `main` is not yours, and an unknown origin counts as a fork. */
export function workspaceOnPrBranch(
  pr: Pick<PullRequest, "branch" | "is_fork">,
  workspaces: readonly Workspace[],
  repoId: string,
): Workspace | null {
  if (pr.is_fork !== false || !pr.branch) return null;
  return (
    workspaces.find(
      (w) =>
        w.repository_id === repoId && w.status === "Active" && w.branch_name === pr.branch,
    ) ?? null
  );
}
