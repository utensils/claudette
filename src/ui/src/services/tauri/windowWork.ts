import { invoke } from "@tauri-apps/api/core";

/** What only this window knows and would lose. Mirrors `Report` in
 *  `src-tauri/src/window_work.rs`. */
export interface WindowWork {
  /** Workspaces with a message that waits to be sent. */
  queued_workspaces: string[];
  /** An editor has changes that are nowhere else. */
  unsaved_changes: boolean;
}

export function reportWindowWork(report: WindowWork): Promise<void> {
  return invoke("report_window_work", { report });
}
