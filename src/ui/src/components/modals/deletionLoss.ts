import type { DiffFilesResult } from "../../services/tauri";

/** What deleting a workspace would throw away, from its diff. */
export interface DeletionLoss {
  /** Commits on the branch that aren't on its base branch. */
  commits: number;
  /** Files with staged, unstaged or untracked changes. */
  uncommittedFiles: number;
}

export function deletionLoss(result: DiffFilesResult): DeletionLoss {
  const uncommitted = new Set<string>();
  const staged = result.staged_files;
  if (staged) {
    for (const f of [...staged.staged, ...staged.unstaged, ...staged.untracked]) {
      uncommitted.add(f.path);
    }
  }
  return { commits: result.commits?.length ?? 0, uncommittedFiles: uncommitted.size };
}
