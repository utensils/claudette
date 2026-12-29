/**
 * Pure logic behind the project page's pull request table.
 *
 * Every supplementary field on a `PullRequest` is optional: rows cached by an
 * earlier release, older remote servers and third-party SCM plugins omit them,
 * so nothing here may read absence as a fact about the PR.
 */

import { PROJECT_PULL_REQUEST_LIMIT } from "../../services/tauri/scm";
import type {
  PullRequest,
  RepoPullRequestsPayload,
  ReviewState,
} from "../../types/plugin";

export type PullRequestFilter = "open" | "review" | "mine";

export interface PullRequestQuery {
  search: string;
  /** Label name, or "" for any. */
  label: string;
  /** Login or team slug, lowercased, or "" for anyone. */
  person: string;
}

export const EMPTY_QUERY: PullRequestQuery = { search: "", label: "", person: "" };

const fold = (value: string): string => value.toLowerCase();

export function isSameLogin(a: string, b: string | null | undefined): boolean {
  return !!b && fold(a) === fold(b);
}

/** Lowercased logins (and team slugs) involved in a PR in any role. */
function involved(pr: PullRequest): string[] {
  return [
    pr.author,
    ...(pr.assignees ?? []),
    ...(pr.requested_reviewers ?? []).map((r) => r.login),
    ...(pr.latest_reviews ?? []).map((r) => r.login),
  ]
    .filter(Boolean)
    .map(fold);
}

function matchesSearch(pr: PullRequest, search: string): boolean {
  const needle = fold(search.trim());
  if (!needle) return true;
  // "#12" searches numbers only; bare digits may also be in a title or branch.
  if (needle.startsWith("#")) return String(pr.number).startsWith(needle.slice(1));
  return (
    fold(pr.title).includes(needle) ||
    fold(pr.branch).includes(needle) ||
    String(pr.number).includes(needle)
  );
}

export function filterPullRequests(
  prs: readonly PullRequest[],
  query: PullRequestQuery,
): PullRequest[] {
  return prs.filter(
    (pr) =>
      matchesSearch(pr, query.search) &&
      (!query.label || (pr.labels ?? []).some((l) => l.name === query.label)) &&
      (!query.person || involved(pr).includes(query.person)),
  );
}

export function authoredBy(
  prs: readonly PullRequest[],
  login: string,
): PullRequest[] {
  return prs.filter((pr) => isSameLogin(pr.author, login));
}

export function labelOptions(prs: readonly PullRequest[]): string[] {
  const names = new Set(prs.flatMap((pr) => (pr.labels ?? []).map((l) => l.name)));
  return [...names].sort((a, b) => a.localeCompare(b));
}

export interface PersonOption {
  /** Lowercased, the value `PullRequestQuery.person` holds. */
  value: string;
  name: string;
}

export function personOptions(prs: readonly PullRequest[]): PersonOption[] {
  const byKey = new Map<string, string>();
  for (const pr of prs) {
    const names: [string, string][] = [
      [pr.author, pr.author],
      ...(pr.assignees ?? []).map((a): [string, string] => [a, a]),
      ...(pr.latest_reviews ?? []).map((r): [string, string] => [r.login, r.login]),
      ...(pr.requested_reviewers ?? []).map((r): [string, string] => [
        r.login,
        r.name || r.login,
      ]),
    ];
    for (const [login, name] of names) {
      if (login && !byKey.has(fold(login))) byKey.set(fold(login), name);
    }
  }
  return [...byKey]
    .map(([value, name]) => ({ value, name }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** Whether the list was cut off at the fetch limit. Payloads without
 *  `hit_limit` fall back to comparing the row count with the limit. */
export function hitFetchLimit(payload: RepoPullRequestsPayload): boolean {
  return payload.hit_limit ?? payload.pull_requests.length >= PROJECT_PULL_REQUEST_LIMIT;
}

export type PersonState =
  | "author"
  | "assigned"
  /** Listed as a reviewer by a provider that doesn't say who has reviewed. */
  | "reviewer"
  | "requested"
  | "approved"
  | "changes_requested"
  | "commented"
  | "dismissed"
  | "reviewed";

export interface Person {
  key: string;
  name: string;
  state: PersonState;
  isYou: boolean;
}

const REVIEW_PERSON_STATE: Record<ReviewState, PersonState> = {
  APPROVED: "approved",
  CHANGES_REQUESTED: "changes_requested",
  COMMENTED: "commented",
  DISMISSED: "dismissed",
  UNKNOWN: "reviewed",
};

/** Whether the provider says who has reviewed. GitLab doesn't, and keeps a
 *  reviewer listed after they do, so a listed reviewer is not a pending one. */
function reportsReviews(pr: PullRequest): boolean {
  return pr.latest_reviews != null;
}

/**
 * The PR's author and, separately, everyone else on it, one entry each.
 * Reviewers come before people who are only assigned. An outstanding request
 * wins over an earlier verdict: the person has been asked to look again.
 */
export function pullRequestPeople(
  pr: PullRequest,
  currentUser: string | null | undefined,
): { author: Person | null; others: Person[] } {
  const isYou = (login: string) => isSameLogin(login, currentUser);
  const authorKey = fold(pr.author);
  const others = new Map<string, Person>();
  const put = (login: string, name: string, state: PersonState, team = false) => {
    if (!login || (!team && fold(login) === authorKey)) return;
    const key = team ? `team:${fold(login)}` : fold(login);
    others.set(key, { key, name, state, isYou: !team && isYou(login) });
  };
  for (const r of pr.latest_reviews ?? []) put(r.login, r.login, REVIEW_PERSON_STATE[r.state]);
  const listed: PersonState = reportsReviews(pr) ? "requested" : "reviewer";
  for (const r of pr.requested_reviewers ?? []) {
    put(r.login, r.name || r.login, listed, r.kind === "team");
  }
  for (const login of pr.assignees ?? []) {
    if (!others.has(fold(login))) put(login, login, "assigned");
  }
  const author: Person | null = pr.author
    ? { key: authorKey, name: pr.author, state: "author", isYou: isYou(pr.author) }
    : null;
  return { author, others: [...others.values()] };
}

/** Whether the row says anything about review at all. A row cached before
 *  these fields existed comes back with empty lists and nulls, which must not
 *  read as "nobody is assigned". */
function hasReviewDetails(pr: PullRequest): boolean {
  return (
    !!pr.updated_at ||
    !!pr.head_sha ||
    !!pr.review_decision ||
    !!pr.latest_reviews?.length ||
    !!pr.requested_reviewers?.length
  );
}

type Reviewer = { name: string; isYou: boolean };

export type ReviewSummary =
  | { kind: "draft" }
  | { kind: "your_review"; approvals: number }
  | { kind: "changes_requested"; by: string | null; byYou: boolean; at: string | null }
  | { kind: "approved"; approvals: number }
  | { kind: "waiting"; from: Reviewer[] }
  | { kind: "review_required"; approvals: number; commenters: Reviewer[] }
  | { kind: "commented"; commenters: Reviewer[] }
  | { kind: "none" }
  // The two below are all that can be said when reviews aren't reported.
  | { kind: "you_reviewer" }
  | { kind: "reviewers"; from: Reviewer[] };

export function reviewSummary(
  pr: PullRequest,
  currentUser: string | null | undefined,
  /** The provider's review-requested list holds this PR, which also covers
   *  requests made to a team the user is in. */
  inReviewQueue: boolean,
): ReviewSummary | null {
  if (pr.draft || pr.state === "draft") return { kind: "draft" };
  const reported = reportsReviews(pr);
  const requested = pr.requested_reviewers ?? [];
  const reviews = pr.latest_reviews ?? [];
  const approvals = reviews.filter((r) => r.state === "APPROVED").length;
  const listed = (): Reviewer[] =>
    requested.map((r) => ({
      name: r.name || r.login,
      isYou: r.kind !== "team" && isSameLogin(r.login, currentUser),
    }));
  const askedOfYou = inReviewQueue || listed().some((r) => r.isYou);
  if (askedOfYou && reported) return { kind: "your_review", approvals };

  const decision = pr.review_decision;
  const objections = reviews
    .filter((r) => r.state === "CHANGES_REQUESTED")
    .sort((a, b) => (b.submitted_at ?? "").localeCompare(a.submitted_at ?? ""));
  if (decision === "CHANGES_REQUESTED" || (!decision && objections.length > 0)) {
    const latest = objections[0];
    return {
      kind: "changes_requested",
      by: latest?.login ?? null,
      byYou: !!latest && isSameLogin(latest.login, currentUser),
      at: latest?.submitted_at ?? null,
    };
  }
  if (!reported) {
    if (decision === "APPROVED") return { kind: "approved", approvals: 0 };
    if (askedOfYou) return { kind: "you_reviewer" };
    return requested.length > 0 ? { kind: "reviewers", from: listed() } : null;
  }
  if (!hasReviewDetails(pr)) return null;
  if (decision === "APPROVED" || (!decision && approvals > 0 && requested.length === 0)) {
    return { kind: "approved", approvals };
  }
  if (requested.length > 0) return { kind: "waiting", from: listed() };
  const commenters = reviews
    .filter((r) => r.state === "COMMENTED")
    .map((r) => ({ name: r.login, isYou: isSameLogin(r.login, currentUser) }));
  if (decision === "REVIEW_REQUIRED") {
    return { kind: "review_required", approvals, commenters };
  }
  return commenters.length > 0 ? { kind: "commented", commenters } : { kind: "none" };
}

/** A provider's URL is stranger-supplied: only web links are opened. */
export function isWebUrl(url: string): boolean {
  return /^https?:\/\//i.test(url);
}

export type ChecksSummary =
  | { kind: "failing"; count: number | null }
  | { kind: "success" }
  | { kind: "pending" };

export function checksSummary(pr: PullRequest): ChecksSummary | null {
  // A failing count is reported even while other checks are still running.
  if (pr.failing_checks) return { kind: "failing", count: pr.failing_checks };
  if (pr.ci_status === "failure") return { kind: "failing", count: null };
  if (pr.ci_status === "success") return { kind: "success" };
  if (pr.ci_status === "pending") return { kind: "pending" };
  return null;
}

/** A provider's label colour as a CSS colour, or null. It is stranger-supplied
 *  text headed for a style attribute, so only a plain hex value passes. */
export function labelColor(color: string | null | undefined): string | null {
  const match = /^#?([0-9a-f]{6}|[0-9a-f]{3})$/i.exec(color ?? "");
  return match ? `#${match[1]}` : null;
}

export type ProviderCli = { name: string; login: string };

export function providerCli(provider: string | null | undefined): ProviderCli | null {
  if (provider === "scm-github") return { name: "GitHub", login: "gh auth login" };
  if (provider === "scm-gitlab") return { name: "GitLab", login: "glab auth login" };
  return null;
}

/** The plugin runtime words every sign-in failure "… is not authenticated". */
export function isSignInError(error: string | null | undefined): boolean {
  return !!error && /is not authenticated|auth login/i.test(error);
}
