import type { FactoryHealth } from "../../../types/factory";

/** A translation key under `factoryPortfolio` and its values. */
export interface HealthLine {
  key: string;
  params: Record<string, string | number>;
}

export interface HealthFormat {
  /** Whole seconds as "2 h 10 min". */
  duration: (seconds: number) => string;
  /** Days allowed: a long pause reads "2 days". */
  pause: (seconds: number) => string;
  usd: (amount: number) => string;
}

/**
 * One sentence of health as a key plus values. Core sends kinds and numbers;
 * the wording is here. A draft is never "working" or "stalled" (core gives it
 * `never_started`), and a pause never says who paused: `by_owner` is not
 * populated.
 */
export function healthLine(health: FactoryHealth | null | undefined, fmt: HealthFormat): HealthLine {
  if (!health) return { key: "health.unknown", params: {} };
  const d = health.detail;
  switch (health.kind) {
    case "waiting_on_you":
      return { key: "health.waiting_on_you", params: { count: d.count ?? 0 } };
    case "budget": {
      if (d.spent_usd == null || d.budget_usd == null) {
        return { key: d.held ? "health.budget_plain_held" : "health.budget_plain", params: {} };
      }
      return {
        key: d.held ? "health.budget_held" : "health.budget",
        params: { spent: fmt.usd(d.spent_usd), budget: fmt.usd(d.budget_usd) },
      };
    }
    case "stalled": {
      if (d.longest_seconds == null) return { key: "health.stalled_plain", params: {} };
      const duration = fmt.duration(d.longest_seconds);
      if (d.lead) return { key: "health.stalled_lead", params: { duration } };
      return { key: `health.stalled_cause.${d.cause ?? "run_silent"}`, params: { duration } };
    }
    case "capacity":
      return d.queued
        ? { key: "health.capacity_queued", params: { count: d.queued } }
        : { key: "health.capacity", params: {} };
    case "paused":
      return d.seconds != null
        ? { key: "health.paused_for", params: { duration: fmt.pause(d.seconds) } }
        : { key: "health.paused", params: {} };
    case "never_started":
      return { key: "health.never_started", params: {} };
    case "done":
      return { key: "health.done", params: {} };
    case "on_track":
      return d.eta_seconds != null
        ? { key: "health.on_track_eta", params: { duration: fmt.duration(d.eta_seconds) } }
        : { key: "health.on_track", params: {} };
  }
}
