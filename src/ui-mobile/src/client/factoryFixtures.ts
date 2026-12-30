import { num, str, type Json } from "./decode";
import type {
  FactoriesPortfolio,
  FactoryEvent,
  FactoryOverview,
  NeedItem,
  PortfolioRow,
  ReviewLoopAnswer,
  ReviewLoopAnswerOutcome,
  ReviewRoundDetail,
} from "./factories";

// The mock desktop's factories (#1187), shaped as the host sends them: the
// board's "Checkout revamp" and a paused "Docs refresh". Decisions change
// the state the way the host does (the item leaves `needs_you`, a second
// decision fails with the host's "already decided" text) and announce
// `factory-updated`.

export const CHECKOUT_ID = "fac-checkout";
export const DOCS_ID = "fac-docs";
/** The approval of "Saved payment methods" (PR #418). */
export const APPROVAL_ACTION_ID = 41;
/** The lead's escalation question. */
export const LEAD_ASK_ACTION_ID = 42;
/** The review loop's ask on "Order history pagination". */
export const LOOP_ASK_ACTION_ID = 43;
export const LOOP_TASK_ID = "task-orders";

function need(fields: Partial<NeedItem> & Pick<NeedItem, "kind" | "summary">): NeedItem {
  return {
    task_id: null,
    task_title: null,
    event_id: null,
    run_id: null,
    since: "2026-12-09T09:12:00Z",
    waiting_seconds: 1680,
    pr_number: null,
    pr_url: null,
    review: null,
    merge_after_approval: false,
    budget_reached: false,
    ...fields,
  };
}

function checkoutOverview(): FactoryOverview {
  return {
    factory_id: CHECKOUT_ID,
    name: "Checkout revamp",
    status: "active",
    health: { kind: "waiting_on_you", detail: { count: 3, oldest_seconds: 1680 } },
    spend: { spent_usd: 28.52, budget_usd: 60, projected_usd: 51.4, over_budget: false },
    done: 3,
    total: 14,
    stage_counts: { backlog: 5, in_flight: 4, in_review: 1, awaiting_approval: 1, done: 3 },
    max_workers: 4,
    workers_busy: 2,
    needs_you: [
      need({
        kind: "approval",
        task_id: "task-saved-payments",
        task_title: "Saved payment methods",
        event_id: APPROVAL_ACTION_ID,
        summary: "Approve: Saved payment methods",
        pr_number: 418,
        pr_url: "https://github.com/acme/shop/pull/418",
        review: { reviewers: 3, reported: 3, approve: 3, changes_requested: 0, blocking: 0, open_blocking: 0 },
        merge_after_approval: true,
      }),
      need({
        kind: "action",
        event_id: LEAD_ASK_ACTION_ID,
        summary:
          "Order history pagination failed review twice. Move to implement-risky (+$1.05)?",
        waiting_seconds: 540,
      }),
      need({
        kind: "action",
        task_id: LOOP_TASK_ID,
        task_title: "Order history pagination",
        event_id: LOOP_ASK_ACTION_ID,
        summary: "Review loop: 2 rounds done, 1 blocking finding left",
        waiting_seconds: 300,
      }),
    ],
    lanes: [
      {
        slot: 1,
        run: {
          run_id: "run-webhook",
          task_id: "task-webhook",
          task_title: "Webhook signature check",
          role: "implement-risky",
          role_label: "Implement (risky)",
          role_kind: "implement",
          backend_id: "anthropic",
          model: "claude-opus-5-5",
          status: "running",
          age_seconds: 660,
          cost_usd: 2.1,
        },
      },
      {
        slot: 2,
        run: {
          run_id: "run-autocomplete",
          task_id: "task-autocomplete",
          task_title: "Address autocomplete",
          role: "implement-routine",
          role_label: "Implement (routine)",
          role_kind: "implement",
          backend_id: "codex",
          model: "gpt-6.2-sol",
          status: "running",
          age_seconds: 420,
          cost_usd: 0.84,
        },
      },
      { slot: 3, run: null },
      { slot: 4, run: null },
    ],
    lead: { state: "waiting_for_run", run_id: "run-lead", backend_id: "anthropic", model: "claude-opus-5-5" },
    pr_number: null,
    pr_url: null,
  };
}

function docsOverview(): FactoryOverview {
  return {
    factory_id: DOCS_ID,
    name: "Docs refresh",
    status: "paused",
    health: { kind: "paused", detail: {} },
    spend: { spent_usd: 4.1, budget_usd: null, over_budget: false },
    done: 6,
    total: 9,
    stage_counts: { backlog: 3, in_flight: 0, in_review: 0, awaiting_approval: 0, done: 6 },
    max_workers: 2,
    workers_busy: 0,
    needs_you: [],
    lanes: [
      { slot: 1, run: null },
      { slot: 2, run: null },
    ],
    lead: { state: "stopped", run_id: null, backend_id: null, model: null },
    pr_number: null,
    pr_url: null,
  };
}

function loopRounds(): ReviewRoundDetail[] {
  return [
    { round: 1, open_blocking: 2, ask_open: false, waiting: false, round_cost_usd: 0.62 },
    {
      round: 2,
      open_blocking: 1,
      ask_action_id: LOOP_ASK_ACTION_ID,
      ask_open: true,
      waiting: true,
      options: ["run_round", "accept", "take_over"],
      round_cost_usd: 0.55,
      rounds_counted: 2,
      rounds_allowed: 2,
    },
  ];
}

function row(o: FactoryOverview): PortfolioRow {
  return {
    factory_id: o.factory_id,
    name: o.name,
    status: o.status,
    health: o.health,
    needs_you: o.needs_you.length,
    needs_you_oldest_seconds: o.needs_you.length
      ? Math.max(...o.needs_you.map((n) => n.waiting_seconds))
      : null,
    spent_usd: o.spend.spent_usd,
    budget_usd: o.spend.budget_usd,
    done: o.done,
    total: o.total,
    workers_busy: o.workers_busy,
    max_workers: o.max_workers,
    paused_seconds: o.status === "paused" ? 7200 : null,
  };
}

/** A small portfolio that answers the five methods and changes as the host does. */
export class FactoryFixture {
  private readonly overviews = new Map<string, FactoryOverview>([
    [CHECKOUT_ID, checkoutOverview()],
    [DOCS_ID, docsOverview()],
  ]);
  private rounds: ReviewRoundDetail[] = loopRounds();
  private nextEvent = 100;

  /** Told which factory a decision changed, and on which connection, as the host's event does. */
  constructor(
    private readonly onChanged: (connectionId: string, factoryId: string) => void = () => {},
  ) {}

  portfolio(): FactoriesPortfolio {
    const rows = [...this.overviews.values()].map(row);
    const waits = rows.flatMap((r) => (r.needs_you_oldest_seconds == null ? [] : [r.needs_you_oldest_seconds]));
    return {
      rows,
      needs_you_total: rows.reduce((n, r) => n + r.needs_you, 0),
      needs_you_oldest_seconds: waits.length ? Math.max(...waits) : null,
    };
  }

  overview(params: Json): FactoryOverview {
    const o = this.overviews.get(str(params, "factory_id") ?? "");
    if (!o) throw `factory not found: ${str(params, "factory_id")}`;
    return structuredClone(o);
  }

  reviewRounds(params: Json): ReviewRoundDetail[] {
    return str(params, "task_id") === LOOP_TASK_ID ? structuredClone(this.rounds) : [];
  }

  complete(params: Json, connectionId: string): FactoryEvent {
    const factoryId = str(params, "factory_id") ?? "";
    const actionId = num(params, "action_id");
    const o = this.overviews.get(factoryId);
    if (!o || actionId === null) throw `owner action not found: ${actionId}`;
    if (actionId === LOOP_ASK_ACTION_ID && this.rounds.some((r) => r.waiting)) {
      throw `owner action ${actionId} is the review loop's question about task ${LOOP_TASK_ID}; answer it instead of marking it done: claudette factory review-loop-answer`;
    }
    const index = o.needs_you.findIndex((n) => n.event_id === actionId);
    if (index < 0) throw `owner action ${actionId} is already done`;
    const [item] = o.needs_you.splice(index, 1);
    const note = str(params, "note") ?? "";
    this.changed(connectionId, factoryId);
    return {
      id: this.nextEvent++,
      factory_id: factoryId,
      task_id: item.task_id,
      kind: "owner_action_done",
      // The host stores the owner's note as the body.
      body: note,
      data: { action_id: actionId },
      created_at: new Date().toISOString(),
    };
  }

  answer(params: Json, connectionId: string): ReviewLoopAnswerOutcome {
    const factoryId = str(params, "factory_id") ?? "";
    const taskId = str(params, "task_id") ?? "";
    const answer = str(params, "answer") as ReviewLoopAnswer;
    const waiting = taskId === LOOP_TASK_ID ? this.rounds.find((r) => r.waiting) : undefined;
    if (!waiting) {
      throw `the review loop of task ${taskId} is not waiting on you: no review round is waiting on an answer`;
    }
    // The host takes no ask id as "whatever round waits"; the phone must
    // always name the one it showed, so the mock refuses a call without it.
    const askActionId = num(params, "ask_action_id");
    if (askActionId === null) throw "ask_action_id: the phone names the ask it answers";
    if (askActionId !== waiting.ask_action_id) {
      throw `the review loop of task ${taskId} is not waiting on you: that round was answered already`;
    }
    if (!waiting.options?.includes(answer)) {
      throw `the review loop of task ${taskId} is not waiting on you: the loop stops after one extra round (then: stop); accept or take it over`;
    }
    this.rounds = this.rounds.map((r) =>
      r === waiting ? { ...r, waiting: false, ask_open: false, options: [] } : r,
    );
    const o = this.overviews.get(factoryId);
    if (o) o.needs_you = o.needs_you.filter((n) => n.event_id !== waiting.ask_action_id);
    this.changed(connectionId, factoryId);
    return {
      task_id: taskId,
      round: waiting.round,
      answer,
      closed_action_id: waiting.ask_action_id,
      event_id: this.nextEvent++,
    };
  }

  private changed(connectionId: string, factoryId: string): void {
    queueMicrotask(() => this.onChanged(connectionId, factoryId));
  }
}
