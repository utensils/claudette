import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import i18n from "../i18n";
import { useAppStore } from "../stores/useAppStore";

interface WorktreeKept {
  workspace_id: string;
  workspace_name: string;
  path: string;
}

/** Says where the files are when an archive had to keep a worktree, whoever
 *  archived it (this window, the CLI, a factory, a merged pull request). */
export function useKeptWorktreeToast(): void {
  useEffect(() => {
    const unlisten = listen<WorktreeKept>("workspace-worktree-kept", ({ payload }) => {
      const { workspace_name: name, path } = payload;
      useAppStore.getState().addToast(i18n.t("sidebar:archive_kept_files", { name, path }));
    });
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, []);
}
