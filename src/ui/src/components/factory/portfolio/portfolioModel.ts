import type {
  DeliveryMode,
  Factory,
  FactoryOverviewRow,
  FactoryRun,
  FactoryTask,
  HealthKind,
  UsageTotals,
} from "../../../types/factory";
import { healthLine, type HealthFormat, type HealthLine } from "../shared/health";
import type { FactoryAgentState } from "../shared/runAgentState";

export { healthLine };
export type PortfolioFormat = HealthFormat;
export type { HealthLine };

/** Most urgent first; the default order of the table. */
const SEVERITY: Record<HealthKind, number> = {
  waiting_on_you: 0,
  stalled: 1,
  budget: 2,
  capacity: 3,
  on_track: 4,
  paused: 5,
  never_started: 6,
  done: 7,
};

export interface PortfolioRow {
  factoryId: string;
  repositoryId: string;
  name: string;
  repositoryName: string | null;
  glyph: FactoryAgentState;
  healthKind: HealthKind | null;
  health: HealthLine;
  /** Worker slots against `max_workers`; never lanes. Null: not reported. */
  workers: { busy: number; max: number } | null;
  /** Titles of the tasks implement and fix runs hold right now. */
  workingOn: string[];
  needsYou: number;
  oldestSeconds: number | null;
  done: { done: number; total: number } | null;
  spend: { spent: number | null; budget: number | null; percent: number | null };
  perDay: number[];
  /** Today's spend (the local day), priced or not: see `isPriced`. */
  today: UsageTotals;
  paused: boolean;
  draft: boolean;
  severity: number;
  deliveryMode: DeliveryMode;
  integrationBranch: string | null;
  prNumber: number | null;
  prUrl: string | null;
}

export interface PortfolioSources {
  repositoryNames: ReadonlyMap<string, string>;
  tasksByFactory: Readonly<Record<string, FactoryTask[]>>;
  runsByFactory: Readonly<Record<string, FactoryRun[]>>;
}

/** A factory belongs in the table while it is active or paused. */
export function isListed(row: Pick<FactoryOverviewRow, "status">): boolean {
  return row.status === "active" || row.status === "paused";
}

/** The glyph: needs you, then asleep when paused, done when ended, idle for a
 *  draft, running only while a worker slot is busy. */
export function rowGlyph(kind: HealthKind | null, paused: boolean, draft: boolean, busy: number): FactoryAgentState {
  if (kind === "waiting_on_you") return "needs-you";
  if (paused || kind === "paused") return "sleeping";
  if (kind === "done") return "done";
  if (draft || kind === "never_started") return "idle";
  return busy > 0 ? "running" : "idle";
}

function workingOn(
  factoryId: string,
  src: PortfolioSources,
): string[] {
  const runs = src.runsByFactory[factoryId] ?? [];
  const tasks = src.tasksByFactory[factoryId] ?? [];
  const titles = new Map(tasks.map((t) => [t.id, t.title]));
  const out: string[] = [];
  for (const run of runs) {
    if (run.task_id == null) continue;
    if (run.role_kind !== "implement" && run.role_kind !== "fix") continue;
    if (run.status !== "running" && run.status !== "queued") continue;
    const title = titles.get(run.task_id);
    if (title && !out.includes(title)) out.push(title);
  }
  return out;
}

export function buildRow(row: FactoryOverviewRow, src: PortfolioSources, fmt: PortfolioFormat): PortfolioRow {
  const kind = row.health?.kind ?? null;
  const paused = row.status === "paused";
  const draft = row.never_started === true || kind === "never_started";
  const busy = row.workers_busy ?? 0;
  const budget = row.budget_usd != null && row.budget_usd > 0 ? row.budget_usd : null;
  const spent = row.spent_usd ?? null;
  const live = !paused && !draft;
  return {
    factoryId: row.factory_id,
    repositoryId: row.repository_id ?? "",
    name: row.name,
    repositoryName: row.repository_id ? (src.repositoryNames.get(row.repository_id) ?? null) : null,
    glyph: rowGlyph(kind, paused, draft, busy),
    healthKind: kind,
    health: healthLine(row.health, fmt),
    workers: row.max_workers != null && row.max_workers > 0 ? { busy: live ? busy : 0, max: row.max_workers } : null,
    workingOn: live && busy > 0 ? workingOn(row.factory_id, src) : [],
    needsYou: row.needs_you ?? 0,
    oldestSeconds: row.needs_you_oldest_seconds ?? null,
    done: row.total != null ? { done: row.done ?? 0, total: row.total } : null,
    spend: {
      spent,
      budget,
      percent: spent != null && budget != null ? Math.round((spent / budget) * 100) : null,
    },
    perDay: row.done_per_day ?? [],
    today: row.today,
    paused,
    draft,
    severity: kind ? SEVERITY[kind] : 8,
    deliveryMode: row.delivery_mode ?? "per_task_pr",
    integrationBranch: row.integration_branch ?? null,
    prNumber: row.pr_number ?? null,
    prUrl: row.pr_url ?? null,
  };
}

export function buildRows(
  rows: readonly FactoryOverviewRow[],
  src: PortfolioSources,
  fmt: PortfolioFormat,
  repositoryId?: string,
): PortfolioRow[] {
  return rows
    .filter((r) => isListed(r) && (!repositoryId || r.repository_id === repositoryId))
    .map((r) => buildRow(r, src, fmt));
}

export type SortKey = "attention" | "name" | "health" | "needs" | "spend";
export interface SortState {
  key: SortKey;
  /** Reverse of the key's natural order. */
  reversed: boolean;
}

function byName(a: PortfolioRow, b: PortfolioRow): number {
  return a.name.localeCompare(b.name) || a.factoryId.localeCompare(b.factoryId);
}

/** Each key's natural order: names A to Z, the rest most urgent or biggest first. */
const COMPARE: Record<SortKey, (a: PortfolioRow, b: PortfolioRow) => number> = {
  attention: (a, b) => b.needsYou - a.needsYou || a.severity - b.severity || byName(a, b),
  name: byName,
  health: (a, b) => a.severity - b.severity || byName(a, b),
  needs: (a, b) => b.needsYou - a.needsYou || byName(a, b),
  spend: (a, b) => (b.spend.spent ?? -1) - (a.spend.spent ?? -1) || byName(a, b),
};

export function sortRows(rows: readonly PortfolioRow[], sort: SortState): PortfolioRow[] {
  const compare = COMPARE[sort.key];
  return [...rows].sort((a, b) => (sort.reversed ? compare(b, a) : compare(a, b)));
}

export function filterRows(rows: readonly PortfolioRow[], needsYouOnly: boolean): PortfolioRow[] {
  return needsYouOnly ? rows.filter((r) => r.needsYou > 0) : [...rows];
}

export interface PortfolioCounts {
  active: number;
  paused: number;
  /** Drafts: listed, but not counted as active. */
  notStarted: number;
}

export function countRows(rows: readonly PortfolioRow[]): PortfolioCounts {
  let active = 0;
  let paused = 0;
  let notStarted = 0;
  for (const r of rows) {
    if (r.paused) paused += 1;
    else if (r.draft) notStarted += 1;
    else active += 1;
  }
  return { active, paused, notStarted };
}

export interface PortfolioTotals {
  workers: { busy: number; max: number } | null;
  needsYou: number;
  done: { done: number; total: number } | null;
  spent: number | null;
  /** Only when every row that reports spend has a budget. */
  budget: number | null;
}

export function portfolioTotals(rows: readonly PortfolioRow[]): PortfolioTotals {
  let busy = 0;
  let max = 0;
  let workers = false;
  let needsYou = 0;
  let done = 0;
  let total = 0;
  let doneSeen = false;
  let spent = 0;
  let spentSeen = false;
  let budget = 0;
  let allBudgeted = true;
  for (const r of rows) {
    needsYou += r.needsYou;
    if (r.workers && !r.paused && !r.draft) {
      workers = true;
      busy += r.workers.busy;
      max += r.workers.max;
    }
    if (r.done) {
      doneSeen = true;
      done += r.done.done;
      total += r.done.total;
    }
    if (r.spend.spent != null) {
      spentSeen = true;
      spent += r.spend.spent;
      if (r.spend.budget == null) allBudgeted = false;
      else budget += r.spend.budget;
    }
  }
  return {
    workers: workers ? { busy, max } : null,
    needsYou,
    done: doneSeen ? { done, total } : null,
    spent: spentSeen ? spent : null,
    budget: spentSeen && allBudgeted ? budget : null,
  };
}

export interface InboxSummary {
  total: number;
  /** Factories with something waiting, most first (oldest wait breaks a tie). */
  perFactory: { factoryId: string; name: string; count: number }[];
  oldestSeconds: number | null;
  /** The factory "Review them" opens. */
  target: string | null;
}

export function inboxSummary(rows: readonly PortfolioRow[]): InboxSummary {
  const waiting = rows
    .filter((r) => r.needsYou > 0)
    .sort(
      (a, b) =>
        b.needsYou - a.needsYou || (b.oldestSeconds ?? -1) - (a.oldestSeconds ?? -1) || byName(a, b),
    );
  const oldest = waiting.reduce<number | null>(
    (acc, r) => (r.oldestSeconds != null && (acc == null || r.oldestSeconds > acc) ? r.oldestSeconds : acc),
    null,
  );
  return {
    total: waiting.reduce((n, r) => n + r.needsYou, 0),
    perFactory: waiting.map((r) => ({ factoryId: r.factoryId, name: r.name, count: r.needsYou })),
    oldestSeconds: oldest,
    target: waiting[0]?.factoryId ?? null,
  };
}

/** Factory in the store for a row, if the sidebar has loaded it. */
export function findFactory(factories: readonly Factory[], id: string): Factory | undefined {
  return factories.find((f) => f.id === id);
}
