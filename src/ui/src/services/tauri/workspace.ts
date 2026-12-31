import { invoke } from "@tauri-apps/api/core";
import { sendRemoteCommand } from "./remote";
import { remoteConnectionForWorkspace } from "./remoteRouting";
import type { BackendWorkspace } from "../../types";
import type { CreateWorkspaceResult, SetupResult } from "../../types/repository";
import type { WorkspaceEnvTrustNeededPayload } from "../../types/env";
import type { RepositoryInputValues } from "../../types/repositoryInput";

export function createWorkspace(
  repoId: string,
  name: string,
  skipSetup?: boolean,
  /** Values for the repo's declared `required_inputs`. Omit when the repo
   *  has no schema (the backend ignores the field in that case). */
  inputValues?: RepositoryInputValues | null,
): Promise<CreateWorkspaceResult> {
  return invoke("create_workspace", {
    repoId,
    name,
    skipSetup: skipSetup ?? false,
    inputValues: inputValues ?? null,
  });
}

export interface ForkWorkspaceResult {
  /** Backend row: lacks `remote_connection_id`; stamp before storing. */
  workspace: BackendWorkspace;
  session_resumed: boolean;
}

export function forkWorkspaceAtCheckpoint(
  workspaceId: string,
  checkpointId: string
): Promise<ForkWorkspaceResult> {
  return invoke("fork_workspace_at_checkpoint", { workspaceId, checkpointId });
}

export function runWorkspaceSetup(
  workspaceId: string
): Promise<SetupResult | null> {
  return invoke("run_workspace_setup", { workspaceId });
}

export function prepareWorkspaceEnvironment(
  workspaceId: string
): Promise<WorkspaceEnvTrustNeededPayload | null> {
  return invoke("prepare_workspace_environment", { workspaceId });
}

export function archiveWorkspace(id: string, skipArchiveScript?: boolean): Promise<boolean> {
  return invoke("archive_workspace", { id, skipArchiveScript: skipArchiveScript ?? false });
}

/** Put a local workspace to sleep: stops its agent processes and watchers,
 *  and the background loops (SCM polling, branch reconcile, scheduled
 *  tasks) skip it until it wakes. Terminals are closed by the frontend. */
export function sleepWorkspace(id: string): Promise<void> {
  return invoke("sleep_workspace", { id });
}

/** Wake a sleeping local workspace. Resolves to whether it was asleep. */
export function wakeWorkspace(id: string): Promise<boolean> {
  return invoke("wake_workspace", { id });
}

/** The commit a workspace is on, to show before `allowWorkspaceCode`. */
export async function workspaceCodeHead(id: string): Promise<string> {
  const connectionId = remoteConnectionForWorkspace(id);
  if (connectionId) {
    const result = (await sendRemoteCommand(connectionId, "workspace_code_head", {
      workspace_id: id,
    })) as { head_sha: string };
    return result.head_sha;
  }
  return invoke("workspace_code_head", { id });
}

/** Let an untrusted workspace's own code run: scripts, env providers, agent
 *  config. Only for an explicit user action. Refused when the workspace is no
 *  longer on `headSha`, the commit the user was shown. Resolves to whether it
 *  was untrusted. */
export async function allowWorkspaceCode(id: string, headSha: string): Promise<boolean> {
  const connectionId = remoteConnectionForWorkspace(id);
  if (connectionId) {
    const result = (await sendRemoteCommand(connectionId, "allow_workspace_code", {
      workspace_id: id,
      head_sha: headSha,
    })) as { changed: boolean };
    return result.changed;
  }
  return invoke("allow_workspace_code", { id, headSha });
}

/** Someone on the local socket (the CLI) asks to allow a workspace's code. */
export interface AllowCodeRequest {
  request_id: string;
  workspace_id: string;
  workspace_name: string;
  head_sha: string;
}

export const ALLOW_CODE_REQUESTED = "allow-code-requested";
/** Carries `{ request_id }`: answered, or nobody waits any more. */
export const ALLOW_CODE_REQUEST_CLOSED = "allow-code-request-closed";

/** Answer an `AllowCodeRequest`. Resolves to whether the code was untrusted. */
export function answerAllowCodeRequest(requestId: string, allowed: boolean): Promise<boolean> {
  return invoke("answer_allow_code_request", { requestId, allowed });
}

/** Restore an archived workspace; resolves to its recreated worktree path. */
export async function restoreWorkspace(id: string): Promise<string> {
  const connectionId = remoteConnectionForWorkspace(id);
  if (connectionId) {
    const result = (await sendRemoteCommand(connectionId, "restore_workspace", {
      workspace_id: id,
    })) as { worktree_path: string };
    return result.worktree_path;
  }
  return invoke("restore_workspace", { id });
}

export function renameWorkspace(id: string, newName: string): Promise<void> {
  return invoke("rename_workspace", { id, newName });
}

/**
 * Reassign per-repository workspace sort_order to match the supplied id
 * sequence. Backend ignores ids that don't belong to `repositoryId`, so a
 * client bug can't move workspaces across repos.
 */
export function reorderWorkspaces(
  repositoryId: string,
  workspaceIds: string[],
): Promise<void> {
  return invoke("reorder_workspaces", { repositoryId, workspaceIds });
}

export function deleteWorkspace(id: string): Promise<void> {
  return invoke("delete_workspace", { id });
}

export interface BulkDeleteFailure {
  id: string;
  error: string;
}

export interface BulkDeleteResult {
  deleted: string[];
  failed: BulkDeleteFailure[];
  /**
   * IDs that were skipped because the user cancelled mid-batch. These
   * rows are untouched in the DB — re-running cleanup picks them up.
   * Empty when the run finished naturally.
   */
  cancelled: string[];
  /** Worktrees that archiving kept because of uncommitted files. Deleting
   *  the workspace leaves them on disk, and nothing leads to them any more. */
  kept_worktrees: { id: string; path: string }[];
}

/**
 * `requestId` identifies the run for two purposes: (a) so the backend
 * can emit `bulk-cleanup-progress` events tagged with the same id, which
 * lets the modal filter out unrelated runs; and (b) so `cancelWorkspacesBulk`
 * can target this specific run. Generate a fresh UUID per click —
 * reusing one across clicks would let a stale cancel land on a new run.
 *
 * Pass `null` for headless / CLI-style use (no live progress, no cancel).
 */
export function deleteWorkspacesBulk(
  ids: string[],
  requestId: string | null,
): Promise<BulkDeleteResult> {
  return invoke("delete_workspaces_bulk", { ids, requestId });
}

/**
 * Cooperatively cancel a bulk delete in flight. Idempotent — flipping
 * a flag for an already-completed run is a no-op. Resolves to `true`
 * when a matching run was found and signalled, `false` otherwise.
 */
export function cancelWorkspacesBulk(requestId: string): Promise<boolean> {
  return invoke("cancel_workspaces_bulk", { requestId });
}

/**
 * Per-row payload from the `bulk-cleanup-progress` Tauri event. Emitted
 * once per workspace as the run iterates, in the same order the rows
 * are processed. `status` is one of:
 *   - `"deleted"` — DB row is gone; worktree/branch cleanup happens
 *     asynchronously after the event fires.
 *   - `"failed"` — DB delete refused (raced restore, SQLITE_BUSY, etc.);
 *     `error` carries the message.
 *   - `"cancelled"` — user clicked Cancel before this row was attempted;
 *     the DB is untouched.
 */
export interface BulkCleanupProgress {
  requestId: string;
  workspaceId: string;
  name: string;
  status: "deleted" | "failed" | "cancelled";
  error?: string;
}

/**
 * Tell the Rust SCM polling loop which workspace the user is currently
 * viewing. Pass `null` when navigating to the dashboard or a repository
 * overview so the backend drops its hot-tier focus. Selection drives the
 * 30 s polling cadence for the focused workspace and lets idle workspaces
 * back off to longer tier intervals.
 */
export function notifyWorkspaceSelected(workspaceId: string | null): Promise<void> {
  return invoke("notify_workspace_selected", { workspaceId });
}

export interface GeneratedWorkspaceName {
  slug: string;
  display: string;
  message: string | null;
}

export function generateWorkspaceName(): Promise<GeneratedWorkspaceName> {
  return invoke("generate_workspace_name");
}

export function refreshBranches(): Promise<[string, string][]> {
  return invoke("refresh_branches");
}

export function refreshWorkspaceBranch(
  workspaceId: string,
): Promise<string | null> {
  return invoke("refresh_workspace_branch", { workspaceId });
}

export function openWorkspaceInTerminal(worktreePath: string): Promise<void> {
  return invoke("open_workspace_in_terminal", { worktreePath });
}

export function openInEditor(path: string): Promise<void> {
  return invoke("open_in_editor", { path });
}
