import type { TFunction } from "i18next";

/** What an archive left on disk, as the host reports it
 *  (`LeftWorktree` in `src/ops/kept_worktree.rs`). */
export interface LeftWorktree {
  path: string;
  /** A newer host may send one this app doesn't know. */
  why: string;
  detail: string | null;
  /** Whether Restore reopens it as it is. */
  restorable: boolean;
}

/** What a host left when it archived a workspace, from its reply to
 *  `archive_workspace`. An older host answers `null`, or only the path,
 *  which to it always means uncommitted files. */
export function worktreeLeft(reply: unknown): LeftWorktree | null {
  if (typeof reply !== "object" || reply === null) return null;
  const { worktree_left: left, kept_worktree_path: path } = reply as {
    worktree_left?: Partial<LeftWorktree> | null;
    kept_worktree_path?: unknown;
  };
  if (typeof left?.path !== "string") {
    return typeof path === "string" ? { path, why: "uncommitted_files", detail: null, restorable: true } : null;
  }
  return {
    path: left.path,
    why: String(left.why),
    detail: left.detail ?? null,
    restorable: left.restorable === true,
  };
}

const MESSAGES = {
  uncommitted_files: "archive_kept_files",
  unsaved_commits: "archive_kept_commits",
  nested_worktree: "archive_kept_nested",
  not_a_worktree: "archive_kept_unlisted",
  leftover: "archive_kept_leftover",
} as const;

/** Says what was left, why, and what became of the rest. */
export function worktreeLeftMessage(t: TFunction<"sidebar">, name: string, left: LeftWorktree): string {
  const key = MESSAGES[left.why as keyof typeof MESSAGES] ?? "archive_kept_other";
  const next = t(left.restorable ? "archive_kept_reopen" : "archive_kept_checkout_first");
  return t(key, { name, path: left.path, detail: left.detail ?? "", next });
}
