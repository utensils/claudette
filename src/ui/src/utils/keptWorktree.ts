/** The worktree a host kept when it archived a workspace, from its reply to
 *  `archive_workspace`. An older host answers `null`. */
export function keptWorktreePath(reply: unknown): string | null {
  if (typeof reply !== "object" || reply === null) return null;
  const path = (reply as { kept_worktree_path?: unknown }).kept_worktree_path;
  return typeof path === "string" ? path : null;
}
