/**
 * Relative time and silence for running agents.
 *
 * A running agent that has emitted nothing for longer than
 * `AGENT_QUIET_THRESHOLD_MS` reads as quiet. The number mirrors
 * `AGENT_QUIET_THRESHOLD_SECS` in `src/agent/subagent_model.rs` so stall
 * detection outside the UI can share it; `agentSilence.test.ts` keeps the
 * two in step.
 */
export const AGENT_QUIET_THRESHOLD_MS = 60_000;

/** Under this, an event reads as "now" rather than "Ns ago". */
const NOW_WINDOW_MS = 2_000;

/** Compact age: 4s, 74s, 3m, 1h 5m, 3d. Seconds stay exact up to two
 *  minutes so a silence counter visibly counts. */
export function formatAge(ms: number): string {
  const secs = Math.max(0, Math.floor(Number.isFinite(ms) ? ms / 1000 : 0));
  if (secs < 120) return `${secs}s`;
  const minutes = Math.floor(secs / 60);
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return `${hours}h ${minutes % 60}m`;
  return `${Math.floor(hours / 24)}d`;
}

export type AgentRecency =
  /** The last event was within the last couple of seconds. */
  | { kind: "now" }
  /** The last event was `age` ago. */
  | { kind: "ago"; age: string }
  /** Running, and silent for longer than the threshold. */
  | { kind: "quiet"; age: string }
  /** Nothing to say: no event time, or the time doesn't parse. */
  | { kind: "none" };

/**
 * How recently an agent was heard from. Only a running agent can be quiet;
 * a finished one simply reports when it last spoke.
 */
export function agentRecency(
  lastEventAt: string | number | null | undefined,
  now: number,
  running: boolean,
  thresholdMs: number = AGENT_QUIET_THRESHOLD_MS,
): AgentRecency {
  if (lastEventAt == null || lastEventAt === "") return { kind: "none" };
  const at = typeof lastEventAt === "number" ? lastEventAt : Date.parse(lastEventAt);
  if (!Number.isFinite(at)) return { kind: "none" };
  const elapsed = Math.max(0, now - at);
  if (running && elapsed > thresholdMs) return { kind: "quiet", age: formatAge(elapsed) };
  if (elapsed < NOW_WINDOW_MS) return { kind: "now" };
  return { kind: "ago", age: formatAge(elapsed) };
}

/** The latest of several optional timestamps, as epoch ms; null if none parse. */
export function latestTimestamp(
  ...values: ReadonlyArray<string | number | null | undefined>
): number | null {
  let best: number | null = null;
  for (const value of values) {
    if (value == null || value === "") continue;
    const at = typeof value === "number" ? value : Date.parse(value);
    if (Number.isFinite(at) && (best === null || at > best)) best = at;
  }
  return best;
}
