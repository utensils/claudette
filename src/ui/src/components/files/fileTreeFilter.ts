import type { FileEntry } from "../../services/tauri";

export interface FileTreeFilterResult {
  /** Entries whose path contains the query (case-insensitive). */
  entries: FileEntry[];
  /** Every ancestor folder of a match (`src/`, `src/ui/`), expanded while
   *  filtering. Used in place of the stored expansion, which is left
   *  untouched so clearing the filter restores it. */
  expanded: Record<string, boolean>;
}

/**
 * Filter the Files tab's entries by name or path. A query matches any
 * part of the repo-relative path, so `button` finds `ui/Button.tsx` and
 * `ui/` finds everything under that folder. Null for an empty query
 * (no filtering).
 */
export function filterFileEntries(
  entries: readonly FileEntry[],
  query: string,
): FileTreeFilterResult | null {
  const needle = query.trim().toLowerCase();
  if (!needle) return null;
  const kept: FileEntry[] = [];
  const expanded: Record<string, boolean> = {};
  for (const entry of entries) {
    if (!entry.path.toLowerCase().includes(needle)) continue;
    kept.push(entry);
    const parts = entry.path.replace(/\/+$/, "").split("/");
    // Directory entries expand themselves too; files only their parents.
    const depth = entry.is_directory ? parts.length : parts.length - 1;
    let prefix = "";
    for (let i = 0; i < depth; i += 1) {
      prefix += `${parts[i]}/`;
      expanded[prefix] = true;
    }
  }
  return { entries: kept, expanded };
}
