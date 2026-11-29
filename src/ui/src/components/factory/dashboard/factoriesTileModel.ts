import type { FactoryOverviewRow, UsageTotals } from "../../../types/factory";

/** The local day's start as RFC 3339, so "today" is the owner's day. */
export function localMidnightIso(now: Date = new Date()): string {
  const midnight = new Date(now);
  midnight.setHours(0, 0, 0, 0);
  return midnight.toISOString();
}

/** Totals for the tile header, summed over every row. */
export function sumOverview(rows: readonly FactoryOverviewRow[]) {
  const today: UsageTotals = { turns: 0, cost: 0, estimated_cost: 0, unpriced_turns: 0, tokens: 0 };
  let agents = 0;
  let approvals = 0;
  let active = 0;
  for (const r of rows) {
    if (r.status === "active") active += 1;
    agents += r.running_agents;
    approvals += r.awaiting_approval;
    today.turns += r.today.turns;
    today.cost += r.today.cost;
    today.estimated_cost += r.today.estimated_cost;
    today.unpriced_turns += r.today.unpriced_turns;
    today.tokens += r.today.tokens;
  }
  return { active, agents, approvals, today };
}
