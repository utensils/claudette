import type {
  DocumentDecision,
  DocumentDecisionFilter,
  DocumentStatus,
} from "../../../types/documents";

/** Rows asked for at once. The backend allows 500; the view has no paging,
 *  so it says when the list was cut at this many. */
export const DECISIONS_LIMIT = 200;

export interface DecisionsViewFilters {
  /** `null` is all statuses. */
  status: DocumentStatus | null;
  /** Limit to documents written in this repository (`null` is every one). */
  repositoryId: string | null;
}

/** The backend filters (status, repository, newest first); nothing is
 *  filtered or sorted on the client. */
export function decisionsFilter(filters: DecisionsViewFilters): DocumentDecisionFilter {
  const filter: DocumentDecisionFilter = { limit: DECISIONS_LIMIT };
  if (filters.status) filter.status = filters.status;
  if (filters.repositoryId) filter.repository_id = filters.repositoryId;
  return filter;
}

/** Stable React key: a document can hold several decisions. */
export function decisionKey(d: DocumentDecision): string {
  return `${d.document.id}:${d.version}:${d.position}`;
}

/** A superseded document's rows are dimmed. The status word stays beside
 *  the dim, which is never the only signal. */
export function isSupersededDecision(d: DocumentDecision): boolean {
  return d.status === "superseded";
}

/** "Dec 9", with the year when it is not this year. Empty for a date that
 *  does not parse. */
export function formatDecisionDate(iso: string, locale: string, now: Date = new Date()): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  const sameYear = date.getFullYear() === now.getFullYear();
  try {
    return new Intl.DateTimeFormat(locale, {
      month: "short",
      day: "numeric",
      ...(sameYear ? {} : { year: "numeric" }),
    }).format(date);
  } catch {
    return date.toISOString().slice(0, 10);
  }
}

/** The repository "This repo" means: the open workspace's, else the
 *  selected repository. */
export function currentRepositoryId(
  selectedWorkspaceId: string | null,
  selectedRepositoryId: string | null,
  workspaces: readonly { id: string; repository_id: string }[],
): string | null {
  if (selectedWorkspaceId) {
    const ws = workspaces.find((w) => w.id === selectedWorkspaceId);
    if (ws) return ws.repository_id;
  }
  return selectedRepositoryId;
}
