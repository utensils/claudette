import type { SetupResult } from "./repository";
import type { ReviewRun } from "./reviewState";
import type { Workspace } from "./workspace";

export interface PluginInfo {
  name: string;
  display_name: string;
  version: string;
  description: string;
  operations: string[];
  cli_available: boolean;
  remote_patterns: string[];
}

export interface PullRequest {
  number: number;
  title: string;
  state: "open" | "draft" | "merged" | "closed";
  url: string;
  author: string;
  branch: string;
  base: string;
  draft: boolean;
  ci_status: "pending" | "success" | "failure" | null;
  /** RFC 3339 merge time when the provider reports one. Absent on payloads
   *  from older remote servers and on SCM cache rows written before the
   *  field existed, so treat it as optional. */
  merged_at?: string | null;

  // Filled by the project-view list only. Absent (or empty) on cache rows
  // written before they existed and for providers that don't report them.
  labels?: IssueLabel[];
  /** Logins. */
  assignees?: string[];
  requested_reviewers?: RequestedReviewer[];
  /** One per person: their latest approval, change request or dismissal, or
   *  their latest comment if they gave no verdict. Excludes the PR's author.
   *  Absent when the provider doesn't report reviews, which is not `[]`. */
  latest_reviews?: PullRequestReview[];
  review_decision?: ReviewDecision | null;
  additions?: number | null;
  deletions?: number | null;
  /** RFC 3339. */
  updated_at?: string | null;
  head_sha?: string | null;
  /** null or absent means unknown, not "same repository". */
  is_fork?: boolean | null;
  /** Owner of the head repository. */
  head_owner?: string | null;
  failing_checks?: number | null;
}

/** `UNKNOWN` is a value the backend doesn't recognise. */
export type ReviewState =
  | "APPROVED"
  | "CHANGES_REQUESTED"
  | "COMMENTED"
  | "DISMISSED"
  | "UNKNOWN";

export type ReviewDecision =
  | "APPROVED"
  | "CHANGES_REQUESTED"
  | "REVIEW_REQUIRED"
  | "UNKNOWN";

export interface RequestedReviewer {
  /** User login, or the team's slug (`org/team`). */
  login: string;
  /** Display name; set for teams. */
  name: string | null;
  kind: "user" | "team";
}

export interface PullRequestReview {
  login: string;
  state: ReviewState;
  /** RFC 3339. */
  submitted_at: string | null;
}

export interface CiCheck {
  name: string;
  status: "pending" | "success" | "failure" | "cancelled" | "skipped";
  url: string | null;
  started_at: string | null;
}

export interface ScmDetail {
  workspace_id: string;
  pull_request: PullRequest | null;
  ci_checks: CiCheck[];
  provider: string | null;
  error: string | null;
}

export interface CiFailureLog {
  check_name: string;
  log: string;
  url: string | null;
}

export interface ScmSummary {
  hasPr: boolean;
  prState: PullRequest["state"] | null;
  ciState: "success" | "failure" | "pending" | null;
  lastUpdated: number;
}

export interface ScmStatusCacheRow {
  workspace_id: string;
  repo_id: string;
  branch_name: string;
  provider: string | null;
  pr_json: string | null;
  ci_json: string | null;
  error: string | null;
  fetched_at: string;
}

/** A persisted association between an SCM item (issue or PR) and the
 *  workspace created for it via the project-view "Send to new
 *  workspace" gesture. Keyed on `workspace_id` server-side — one
 *  workspace owns at most one item. Mirrors `WorkspaceScmLinkRow` in
 *  `src/db/scm.rs`. */
export interface WorkspaceScmLink {
  workspace_id: string;
  repo_id: string;
  kind: "issue" | "pr";
  number: number;
  url: string;
  title: string;
  created_at: string;
  /** `review` for a workspace made to review the pull request. Missing (an
   *  older backend) means `work`. */
  purpose?: "work" | "review";
  /** The head commit of the last review that finished, and when. */
  reviewed_sha?: string | null;
  /** SQLite's `YYYY-MM-DD HH:MM:SS`, in UTC and without saying so: read it
   *  with `reviewedAtMs`, since `Date.parse` takes it for local time. */
  reviewed_at?: string | null;
  /** The head commit the last review was started on. Missing from an older
   *  backend. Read it through `reviewProgress`. */
  review_head_sha?: string | null;
  /** The last review started since the app was, sent with every change. */
  review_run?: ReviewRun | null;
  /** Set when the link came from a paired machine. */
  remote_connection_id?: string;
}

/** Mirrors `ReviewWorkspaceResult` in
 *  `src-tauri/src/commands/review_workspace.rs`. */
export interface ReviewWorkspaceResult {
  /** `already_running`: a review was under way, so nothing was started. */
  outcome: "created" | "refreshed" | "already_running";
  workspace: Omit<Workspace, "remote_connection_id">;
  default_session_id: string;
  /** Whether the pull request comes from a fork; `null` when nothing was
   *  looked up because a review was running. */
  is_fork: boolean | null;
  head_sha: string | null;
  link: WorkspaceScmLink;
  setup_result: SetupResult | null;
  /** The repository has a setup script that was not run in this new
   *  workspace: it isn't set to run automatically, or `skipSetup` was given.
   *  `runWorkspaceSetup` runs it. */
  setup_skipped: boolean;
  /** Where the prompt of the review just started came from: the user's
   *  setting, `.claudette.json`, the built-in prompt, or this one click.
   *  This and the two below are `null` when a review was already running. */
  prompt_source: "settings" | "repo" | "default" | "request" | null;
  /** The model it runs on; `null` for the app's or the backend's default. */
  model: string | null;
  backend_id: string | null;
}

export interface IssueLabel {
  name: string;
  /** Hex color without leading '#'. May be empty when the provider
   *  doesn't expose label colors. */
  color: string;
}

export interface Issue {
  number: number;
  title: string;
  url: string;
  state: "open" | "closed";
  author: string | null;
  labels: IssueLabel[];
  comment_count: number;
  created_at: string;
  updated_at: string;
}

export type PullRequestScope = "open" | "mine" | "review_requested";

/** Scope filter for the Issues tab. Three options:
 *  - `open` — every open issue on the repo (default)
 *  - `mine` — issues authored by the authenticated CLI user
 *  - `assigned` — issues assigned to the authenticated CLI user
 *
 *  `mine` and `assigned` are kept separate (unlike the PR `mine`, which
 *  is author-only) because the workflows differ: "what did I file?" vs.
 *  "what's on my plate?". GitHub issues have no review-requested concept,
 *  so there's no equivalent of `review_requested` here. */
export type IssueScope = "open" | "mine" | "assigned";

export interface RepoIssuesPayload {
  issues: Issue[];
  scope: IssueScope;
  fetched_at: string;
  error: string | null;
  /** True when the resolved provider doesn't implement `list_issues`.
   *  Distinct from `error`: surface a muted "not supported" hint, not
   *  a retry-able error banner. */
  unsupported: boolean;
  provider: string | null;
}

export interface RepoPullRequestsPayload {
  pull_requests: PullRequest[];
  scope: PullRequestScope;
  fetched_at: string;
  error: string | null;
  unsupported: boolean;
  provider: string | null;
  /** The list is as long as the fetch limit, so there may be more PRs. */
  hit_limit?: boolean;
  /** The user's login on the provider, when it can be determined. */
  current_user?: string | null;
}
