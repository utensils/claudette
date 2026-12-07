import type { DiffFile } from "../../types/diff";

/** Total churn across the workspace's changed files, for the Changes
 *  tab's "vs <base> +N −M" line. Files without counts (binary, or a
 *  server that doesn't send them) add nothing. */
export function changesChurn(files: readonly Pick<DiffFile, "additions" | "deletions">[]): {
  added: number;
  removed: number;
} {
  let added = 0;
  let removed = 0;
  for (const file of files) {
    added += file.additions ?? 0;
    removed += file.deletions ?? 0;
  }
  return { added, removed };
}

/** Split a repo-relative path into the file name and its directory
 *  (`""` for a top-level file), for the name-then-dim-dir row layout. */
export function splitChangePath(path: string): { name: string; dir: string } {
  const normalized = path.replace(/\\/g, "/").replace(/\/+$/, "");
  const slash = normalized.lastIndexOf("/");
  if (slash < 0) return { name: normalized, dir: "" };
  return { name: normalized.slice(slash + 1), dir: normalized.slice(0, slash) };
}

/** The base branch label: the repo's default branch without its remote. */
export function changesBaseLabel(defaultBranch: string | null | undefined): string | null {
  if (!defaultBranch) return null;
  return defaultBranch.replace(/^origin\//, "");
}
