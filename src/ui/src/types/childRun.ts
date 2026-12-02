/** Mirrors `claudette::model::ChildRunStatus`. */
export type ChildRunStatus = "running" | "completed" | "failed" | "stopped" | "lost";

/**
 * A run registered by `claudette agent run` from inside a chat. `pid` is
 * display-only; `log_path` is assigned by the host under its data dir.
 * Mirrors `claudette::model::ChildRun`. From a paired remote host, `command`
 * is only the program name and `log_path` is absent.
 */
export interface ChildRun {
  id: string;
  session_id: string;
  name: string | null;
  command: string;
  harness: string | null;
  pid: number;
  status: ChildRunStatus;
  exit_code: number | null;
  summary: string | null;
  /** Absent for runs on a paired remote host. */
  log_path?: string;
  started_at: string;
  updated_at: string;
  finished_at: string | null;
  stop_requested: boolean;
}

/** Tauri event carrying a full `ChildRun` snapshot after every change. */
export const CHILD_RUN_UPDATED_EVENT = "child-run-updated";
