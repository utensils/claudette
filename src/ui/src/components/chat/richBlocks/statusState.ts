import type { AgentStatusState } from "../../../utils/agentStatusState";

/** Canonical status-row states; each has its own label key. */
export type StatusCanon = "done" | "failed" | "running" | "queued" | "needs_you" | "skipped";

const ALIASES: Record<string, StatusCanon> = {
  done: "done",
  passed: "done",
  pass: "done",
  success: "done",
  succeeded: "done",
  complete: "done",
  completed: "done",
  ok: "done",
  failed: "failed",
  failure: "failed",
  fail: "failed",
  error: "failed",
  errored: "failed",
  running: "running",
  "in-progress": "running",
  in_progress: "running",
  progress: "running",
  started: "running",
  queued: "queued",
  pending: "queued",
  waiting: "queued",
  "needs-you": "needs_you",
  needs_you: "needs_you",
  "needs-input": "needs_you",
  blocked: "needs_you",
  skipped: "skipped",
  cancelled: "skipped",
  canceled: "skipped",
  stopped: "skipped",
};

/** Same glyphs TaskStateIcon uses for tasks, plus needs-you. */
const GLYPH: Record<StatusCanon, AgentStatusState> = {
  done: "done",
  failed: "stopped",
  running: "running",
  queued: "idle",
  needs_you: "needs-you",
  skipped: "sleeping",
};

/** The canonical state, or null for a state we don't know (drawn idle). */
export function canonicalStatus(state: string): StatusCanon | null {
  return Object.prototype.hasOwnProperty.call(ALIASES, state) ? ALIASES[state] : null;
}

export function statusGlyph(state: string): AgentStatusState {
  const canon = canonicalStatus(state);
  return canon ? GLYPH[canon] : "idle";
}
