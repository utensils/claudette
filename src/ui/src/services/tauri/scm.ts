import { invoke } from "@tauri-apps/api/core";
import { sendRemoteCommand } from "./remote";
import type {
  IssueScope,
  PluginInfo,
  PullRequest,
  PullRequestScope,
  RepoIssuesPayload,
  RepoPullRequestsPayload,
  ReviewWorkspaceResult,
  ScmDetail,
  WorkspaceScmLink,
} from "../../types/plugin";

export function listScmProviders(): Promise<PluginInfo[]> {
  return invoke("list_scm_providers");
}

export function getScmProvider(repoId: string): Promise<string | null> {
  return invoke("get_scm_provider", { repoId });
}

export function getRepoWebUrl(repoId: string): Promise<string | null> {
  return invoke("get_repo_web_url", { repoId });
}

export function setScmProvider(repoId: string, pluginName: string): Promise<void> {
  return invoke("set_scm_provider", { repoId, pluginName });
}

export function loadScmDetail(workspaceId: string): Promise<ScmDetail> {
  return invoke("load_scm_detail", { workspaceId });
}

export function scmCreatePr(
  workspaceId: string,
  title: string,
  body: string,
  base: string,
  draft: boolean
): Promise<PullRequest> {
  return invoke("scm_create_pr", { workspaceId, title, body, base, draft });
}

export function scmMergePr(
  workspaceId: string,
  prNumber: number
): Promise<unknown> {
  return invoke("scm_merge_pr", { workspaceId, prNumber });
}

export function listRepoOpenIssues(
  repoId: string,
  scope: IssueScope = "open",
  limit?: number,
): Promise<RepoIssuesPayload> {
  return invoke("list_repo_open_issues", { repoId, scope, limit });
}

/** PRs fetched for the project view. The backend caps it at the same value,
 *  because larger requests time out on GitHub. */
export const PROJECT_PULL_REQUEST_LIMIT = 50;

export function listRepoOpenPullRequests(
  repoId: string,
  scope: PullRequestScope = "open",
  limit: number = PROJECT_PULL_REQUEST_LIMIT,
): Promise<RepoPullRequestsPayload> {
  return invoke("list_repo_open_pull_requests", { repoId, scope, limit });
}

export function refreshRepoScmLists(repoId: string): Promise<void> {
  return invoke("refresh_repo_scm_lists", { repoId });
}

/// Persist the association between a freshly-created workspace and the
/// issue/PR it was spun up for. Returns the saved row (with the
/// DB-assigned `created_at`). Used by `sendToNewWorkspace`.
export function createWorkspaceScmLink(args: {
  workspaceId: string;
  repoId: string;
  kind: "issue" | "pr";
  number: number;
  url: string;
  title: string;
}): Promise<WorkspaceScmLink> {
  return invoke("create_workspace_scm_link", {
    workspaceId: args.workspaceId,
    repoId: args.repoId,
    kind: args.kind,
    number: args.number,
    url: args.url,
    title: args.title,
  });
}

/// Review a pull request in its own read-only workspace: creates it, or moves
/// the existing one to the pull request's current head, and starts the agent.
/// Never selects the workspace. Rejects for a pull request from a fork.
/// `connectionId` names the paired server that owns the repository.
export function createReviewWorkspace(
  args: {
    repoId: string;
    number: number;
    /** The prompt for this review only; the repository's when omitted. May use
     *  the same variables. */
    prompt?: string;
    /** Added after the prompt for this review only, as typed. */
    note?: string;
    backendId?: string;
    model?: string;
    effort?: string;
    inputValues?: Record<string, string>;
    /** Don't run the setup script even if the repository runs it
     *  automatically. */
    skipSetup?: boolean;
  },
  connectionId: string | null = null,
): Promise<ReviewWorkspaceResult> {
  const request = {
    repo_id: args.repoId,
    number: args.number,
    prompt: args.prompt ?? null,
    note: args.note ?? null,
    backend_id: args.backendId ?? null,
    model: args.model ?? null,
    effort: args.effort ?? null,
    input_values: args.inputValues ?? null,
    skip_setup: args.skipSetup ?? false,
  };
  if (connectionId) {
    return sendRemoteCommand(
      connectionId,
      "create_review_workspace",
      request,
    ) as Promise<ReviewWorkspaceResult>;
  }
  return invoke("create_review_workspace", { request });
}
