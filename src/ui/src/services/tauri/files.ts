import { invoke } from "@tauri-apps/api/core";

export interface FileContent {
  path: string;
  content: string | null;
  is_binary: boolean;
  size_bytes: number;
  truncated: boolean;
  /** True when the file path is itself a symlink on disk (the viewer
   *  reads through it, so `content` is the resolved target's text).
   *  Drives the git-gutter skip in `useGitGutter` — git stores symlinks
   *  as the literal target string, which would otherwise paint a solid
   *  "modified" stripe down every line. */
  is_symlink: boolean;
}

export interface FileBytesContent {
  path: string;
  bytes_b64: string;
  size_bytes: number;
  truncated: boolean;
}

export function readWorkspaceFile(
  workspaceId: string,
  relativePath: string,
): Promise<FileContent> {
  return invoke("read_workspace_file", { workspaceId, relativePath });
}

export function readWorkspaceFileForViewer(
  workspaceId: string,
  relativePath: string,
): Promise<FileContent> {
  return invoke("read_workspace_file_for_viewer", {
    workspaceId,
    relativePath,
  });
}

/** Read an agent-managed file (plan, memory note, …) for the read-only
 *  Monaco viewer. `path` is an absolute path; the backend's
 *  `read_agent_managed_file` allow-list validates that it canonicalizes
 *  to a file under a known agent directory and rejects anything else. */
export function readAgentManagedFile(path: string): Promise<FileContent> {
  return invoke("read_agent_managed_file", { path });
}

/** Replace the watch set for `workspaceId` with `paths`. Idempotent —
 *  the file-viewer hook re-asserts the full open-tab list whenever
 *  files are opened or closed. The backend's `FileWatcher` deduplicates
 *  paths and emits `workspace-file-changed` events on change. */
export function watchWorkspaceFiles(
  workspaceId: string,
  paths: string[],
): Promise<void> {
  return invoke("watch_workspace_files", { workspaceId, paths });
}

/** Drop every file watch belonging to `workspaceId`. Called when a
 *  workspace is deleted or archived; the active-workspace switch path
 *  uses `watchWorkspaceFiles` to install the new set, which implicitly
 *  drops paths the previous workspace cared about. */
export function unwatchWorkspaceFiles(workspaceId: string): Promise<void> {
  return invoke("unwatch_workspace_files", { workspaceId });
}

export function readWorkspaceFileBytes(
  workspaceId: string,
  relativePath: string,
): Promise<FileBytesContent> {
  return invoke("read_workspace_file_bytes", { workspaceId, relativePath });
}

export interface BlobAtRevisionContent {
  path: string;
  revision: string;
  content: string | null;
  exists_at_revision: boolean;
}

export function readWorkspaceFileAtRevision(
  workspaceId: string,
  relativePath: string,
  revision: string,
): Promise<BlobAtRevisionContent> {
  return invoke("read_workspace_file_at_revision", {
    workspaceId,
    relativePath,
    revision,
  });
}

/** One numbered line; `n` is 1-based. */
export interface CodeExcerptLine {
  n: number;
  text: string;
}

export interface CodeExcerptDiffLine {
  kind: "add" | "remove" | "context";
  /** Line number at `diff.from`; absent for an add. */
  old_n?: number;
  /** Line number at the excerpt's commit; absent for a remove. */
  new_n?: number;
  text: string;
}

export interface CodeExcerpt {
  /** Full 40-hex SHA the excerpt was read at. */
  commit: string;
  /** Full 40-hex SHA of HEAD when the excerpt was read. */
  head_commit: string;
  /** The range at `commit`, clamped to the end of the file. */
  lines: CodeExcerptLine[];
  /** Line count at `commit`; 0 when the file is missing there. */
  total_lines: number;
  /**
   * Whether the cited lines differ at HEAD. Follows the lines, not their
   * numbers: inserts or deletes above the range leave it false. A file that
   * exists on one side only counts as changed.
   */
  changed_at_head: boolean;
  /** The range as it is at HEAD, numbered as at HEAD. Only when changed. */
  head_lines?: CodeExcerptLine[];
  exists_at_commit: boolean;
  exists_at_head: boolean;
  /** Only when `diffFrom` was given: the range's diff from that commit. */
  diff?: { from: string; lines: CodeExcerptDiffLine[] };
}

/**
 * Prefixes of the typed failures `readWorkspaceCodeExcerpt` rejects with
 * (`"<CODE>: <detail>"`). Other rejections are git or workspace errors.
 */
export const CODE_EXCERPT_ERROR_CODES = [
  "CODE_EXCERPT_INVALID_PATH",
  "CODE_EXCERPT_INVALID_COMMIT",
  "CODE_EXCERPT_INVALID_RANGE",
  "CODE_EXCERPT_UNKNOWN_COMMIT",
  "CODE_EXCERPT_AMBIGUOUS_COMMIT",
  "CODE_EXCERPT_NOT_TEXT",
] as const;

export type CodeExcerptErrorCode = (typeof CODE_EXCERPT_ERROR_CODES)[number];

/** The typed code of a `readWorkspaceCodeExcerpt` rejection, if it has one. */
export function codeExcerptErrorCode(error: unknown): CodeExcerptErrorCode | null {
  const message = typeof error === "string" ? error : error instanceof Error ? error.message : "";
  return CODE_EXCERPT_ERROR_CODES.find((code) => message.startsWith(`${code}:`)) ?? null;
}

/**
 * Lines `from..to` (1-based, inclusive, at most 200) of a workspace file at
 * `commit` (7-40 hex; HEAD when omitted), and whether they changed at HEAD.
 * `diffFrom` (7-40 hex) adds the range's diff from that commit.
 */
export function readWorkspaceCodeExcerpt(
  workspaceId: string,
  relativePath: string,
  from: number,
  to: number,
  options: { commit?: string; diffFrom?: string } = {},
): Promise<CodeExcerpt> {
  return invoke("read_workspace_code_excerpt", {
    workspaceId,
    relativePath,
    commit: options.commit ?? null,
    from,
    to,
    diffFrom: options.diffFrom ?? null,
  });
}

export function writeWorkspaceFile(
  workspaceId: string,
  relativePath: string,
  content: string,
): Promise<void> {
  return invoke("write_workspace_file", {
    workspaceId,
    relativePath,
    content,
  });
}

export interface WorkspacePathMoveResult {
  old_path: string;
  new_path: string;
  is_directory: boolean;
}

export interface WorkspacePathTrashResult {
  old_path: string;
  is_directory: boolean;
  undo_token: string | null;
}

export interface WorkspacePathCreateResult {
  path: string;
}

export interface WorkspacePathRestoreResult {
  restored_path: string;
  is_directory: boolean;
}

export function resolveWorkspacePath(
  workspaceId: string,
  relativePath: string,
): Promise<string> {
  return invoke("resolve_workspace_path", { workspaceId, relativePath });
}

export function openWorkspacePath(
  workspaceId: string,
  relativePath: string,
): Promise<void> {
  return invoke("open_workspace_path", { workspaceId, relativePath });
}

export function revealWorkspacePath(
  workspaceId: string,
  relativePath: string,
): Promise<void> {
  return invoke("reveal_workspace_path", { workspaceId, relativePath });
}

export function createWorkspaceFile(
  workspaceId: string,
  parentRelativePath: string,
  name: string,
): Promise<WorkspacePathCreateResult> {
  return invoke("create_workspace_file", {
    workspaceId,
    parentRelativePath,
    name,
  });
}

export function renameWorkspacePath(
  workspaceId: string,
  relativePath: string,
  newName: string,
): Promise<WorkspacePathMoveResult> {
  return invoke("rename_workspace_path", {
    workspaceId,
    relativePath,
    newName,
  });
}

export function trashWorkspacePath(
  workspaceId: string,
  relativePath: string,
): Promise<WorkspacePathTrashResult> {
  return invoke("trash_workspace_path", { workspaceId, relativePath });
}

export function restoreWorkspacePathFromTrash(
  workspaceId: string,
  relativePath: string,
  undoToken: string | null,
): Promise<WorkspacePathRestoreResult> {
  return invoke("restore_workspace_path_from_trash", {
    workspaceId,
    relativePath,
    undoToken,
  });
}
