import { useEffect, useState } from "react";
import { getAppSetting } from "../../services/tauri";

/**
 * Whether archiving also deletes the branch (Settings › Git, "Delete branch
 * on archive"). Re-read each time `menuOpen` turns true, so a change in
 * Settings shows in the next context menu without a restart.
 */
export function useArchiveDeletesBranch(menuOpen: boolean): boolean {
  const [deletes, setDeletes] = useState(false);
  useEffect(() => {
    if (!menuOpen) return;
    let cancelled = false;
    getAppSetting("git_delete_branch_on_archive")
      .then((value) => {
        if (!cancelled) setDeletes(value === "true");
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [menuOpen]);
  return deletes;
}
