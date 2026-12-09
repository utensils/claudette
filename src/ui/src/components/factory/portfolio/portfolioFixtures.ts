// Fixtures for the portfolio tests, built from the real type definitions.
import type { FactoryHealth, FactoryOverviewRow, HealthDetail, HealthKind } from "../../../types/factory";

export function detail(over: Partial<HealthDetail> = {}): HealthDetail {
  return {
    count: null,
    oldest_seconds: null,
    blocks_tasks: null,
    spent_usd: null,
    budget_usd: null,
    held: false,
    longest_seconds: null,
    cause: null,
    lead: false,
    queued: null,
    by_owner: null,
    seconds: null,
    eta_seconds: null,
    ...over,
  };
}

export function health(kind: HealthKind, over: Partial<HealthDetail> = {}): FactoryHealth {
  return { kind, detail: detail(over) };
}

export function portfolioRow(id: string, over: Partial<FactoryOverviewRow> = {}): FactoryOverviewRow {
  return {
    factory_id: id,
    name: `Factory ${id}`,
    status: "active",
    lead_workspace_id: `lead-${id}`,
    running_agents: 0,
    awaiting_approval: 0,
    open_owner_actions: 0,
    today: { turns: 0, cost: 0, estimated_cost: 0, unpriced_turns: 0, tokens: 0 },
    health: health("on_track"),
    needs_you: 0,
    needs_you_oldest_seconds: null,
    workers_busy: 0,
    lanes_busy: 0,
    max_workers: 3,
    capacity_left: 3,
    done: 0,
    total: 4,
    spent_usd: 0,
    budget_usd: null,
    done_per_day: [0, 0, 0, 0, 0, 0, 0],
    paused_seconds: null,
    never_started: false,
    repository_id: "repo-1",
    delivery_mode: "per_task_pr",
    integration_branch: null,
    pr_number: null,
    pr_url: null,
    ...over,
  };
}
