import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import i18n from "../i18n";
import { useAppStore } from "../stores/useAppStore";
import { type LeftWorktree, worktreeLeftMessage } from "../utils/keptWorktree";

interface WorktreeLeft {
  workspace_id: string;
  workspace_name: string;
  left: LeftWorktree;
}

/** Says where the files are when an archive left a worktree on disk, whoever
 *  archived it (this window, the CLI, a factory, a merged pull request). */
export function useKeptWorktreeToast(): void {
  useEffect(() => {
    const unlisten = listen<WorktreeLeft>("workspace-worktree-left", ({ payload }) => {
      const message = worktreeLeftMessage(i18n.getFixedT(null, "sidebar"), payload.workspace_name, payload.left);
      useAppStore.getState().addToast(message);
    });
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, []);
}
