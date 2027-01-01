/** Full, versioned snapshot emitted by the host after a durable run update. */
export interface SubagentRun {
  session_id: string;
  run_id: string;
  linked_session_id: string | null;
  harness: string;
  parent_run_id: string | null;
  assignment: string | null;
  status: string | null;
  summary: string | null;
  tool_use_id: string | null;
  /** Claude confirmed this background attempt through SendMessage. */
  resume_tool_use_id?: string | null;
  report_kind: string | null;
  report_summary: string | null;
  updated_at: string;
  revision: number;
  /** Model the provider reported for this worker (Codex); absent when it
   *  reported none. */
  model?: string | null;
}

export const EMPTY_RUNS: SubagentRun[] = [];

export function subagentSessionKey(connectionId: string | null, sessionId: string) {
  return JSON.stringify([connectionId, sessionId]);
}
