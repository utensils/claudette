// Pure model of the factory setup sheet: draft tasks, the payload sent to
// `create_factory`, which step a core issue belongs to, and what the lead will
// still ask about. No React, so the rules are testable on their own.
import type {
  CreateFactoryInput,
  DeliveryMode,
  FactoryPermissions,
  NewTaskInput,
  ProposedTask,
  Recipe,
  SetupIssue,
  TaskRisk,
} from "../../../types/factory";

export const SETUP_STEPS = ["goal", "plan", "guardrails"] as const;
export type SetupStep = (typeof SETUP_STEPS)[number];

export const PERMISSION_KEYS = [
  "push_branches",
  "open_prs",
  "mark_ready",
  "merge_after_approval",
  "auto_approve_tasks",
] as const satisfies readonly (keyof FactoryPermissions)[];

export const NO_PERMISSIONS: FactoryPermissions = {
  push_branches: false,
  open_prs: false,
  mark_ready: false,
  merge_after_approval: false,
  auto_approve_tasks: false,
};

/** One row of the editable plan. `key` is stable across reorders; `after` holds the keys it waits for. */
export interface DraftTask {
  key: string;
  title: string;
  risk: TaskRisk | null;
  after: string[];
  spec: string;
  acceptance: string[];
  hotFiles: string[];
  /** From an imported blueprint; the sheet passes these on without showing them. */
  outOfScope?: string;
  implementRole?: string | null;
  reviewRole?: string | null;
}

let nextKey = 1;
export function newTaskKey(): string {
  return `t${nextKey++}`;
}

export function blankTask(title = ""): DraftTask {
  return { key: newTaskKey(), title, risk: null, after: [], spec: "", acceptance: [], hotFiles: [] };
}

/** The plan an agent proposed; its `depends_on` positions become row keys. Out-of-range positions are kept off (core would refuse them). */
export function draftFromProposed(tasks: readonly ProposedTask[]): DraftTask[] {
  const rows = tasks.map((t) => ({
    key: newTaskKey(),
    title: t.title,
    risk: t.risk,
    after: [] as string[],
    spec: t.spec,
    acceptance: [...(t.acceptance ?? [])],
    hotFiles: [...(t.hot_files ?? [])],
    ...(t.out_of_scope && { outOfScope: t.out_of_scope }),
    ...(t.implement_role && { implementRole: t.implement_role }),
    ...(t.review_role && { reviewRole: t.review_role }),
  }));
  tasks.forEach((t, i) => {
    rows[i].after = (t.depends_on ?? []).flatMap((d) =>
      d >= 0 && d < rows.length ? [rows[d].key] : [],
    );
  });
  return rows;
}

export function isRisky(task: DraftTask): boolean {
  return task.risk === "risky";
}

export function moveTask(tasks: readonly DraftTask[], index: number, by: -1 | 1): DraftTask[] {
  const to = index + by;
  if (to < 0 || to >= tasks.length) return [...tasks];
  const next = [...tasks];
  [next[index], next[to]] = [next[to], next[index]];
  return next;
}

/** Remove a row and every dependency on it. */
export function removeTask(tasks: readonly DraftTask[], key: string): DraftTask[] {
  return tasks
    .filter((t) => t.key !== key)
    .map((t) => (t.after.includes(key) ? { ...t, after: t.after.filter((k) => k !== key) } : t));
}

/** The tasks as `create_factory` takes them: dependencies as positions in this list. */
export function toNewTasks(tasks: readonly DraftTask[]): NewTaskInput[] {
  const index = new Map(tasks.map((t, i) => [t.key, i]));
  return tasks
    .filter((t) => t.title.trim() !== "")
    .map((t) => {
      const deps = t.after.flatMap((k) => (index.has(k) ? [index.get(k)!] : []));
      const out: NewTaskInput = {
        factory_id: "",
        title: t.title.trim(),
        spec: t.spec,
        acceptance: t.acceptance,
        out_of_scope: t.outOfScope ?? "",
        risk: t.risk,
        depends_on: [],
        hot_files: t.hotFiles,
      };
      if (deps.length > 0) out.depends_on_index = deps;
      if (t.implementRole) out.implement_role = t.implementRole;
      if (t.reviewRole) out.review_role = t.reviewRole;
      return out;
    });
}

/** Rows with a blank title are dropped when sending, so positions shift: map keys to positions among the kept rows. */
export function keptTasks(tasks: readonly DraftTask[]): DraftTask[] {
  const kept = tasks.filter((t) => t.title.trim() !== "");
  const keys = new Set(kept.map((t) => t.key));
  return kept.map((t) => ({ ...t, after: t.after.filter((k) => keys.has(k)) }));
}

/** A task without the roles the recipe lacks: core refuses those, and the sheet has no field to change them. */
function withKnownRoles(task: NewTaskInput, recipe: Recipe): NewTaskInput {
  const has = (id: string | undefined, kind: "implement" | "review") =>
    recipe.roles.some((r) => r.id === id && r.kind === kind);
  const out = { ...task };
  if (!has(out.implement_role, "implement")) delete out.implement_role;
  if (!has(out.review_role, "review")) delete out.review_role;
  return out;
}

export interface SetupForm {
  repositoryId: string;
  name: string;
  goal: string;
  tasks: readonly DraftTask[];
  /** What the field shows; `null` while untouched (the repository's own default applies). */
  workers: string | null;
  defaultWorkers: number | null;
  budget: string;
  deliveryMode: DeliveryMode;
  integrationBranch: string;
  permissions: FactoryPermissions;
  recipe: Recipe;
  sourceChatSessionId?: string | null;
  proposalId?: string | null;
}

export type BuiltSetup =
  | { ok: true; input: CreateFactoryInput }
  | { ok: false; field: "max_workers" | "budget_usd" };

/**
 * The `create_factory` payload. Only parsing happens here: a worker limit
 * or budget that is not a number cannot be sent at all. Whether the number is
 * acceptable is core's call (`validate_factory_setup`). `start` is left out for a start
 * and `false` for a draft; the chat and proposal ids are left out when unset.
 */
export function buildSetupInput(form: SetupForm, start: boolean): BuiltSetup {
  let maxWorkers: number | null = form.defaultWorkers;
  if (form.workers !== null) {
    const n = Number(form.workers);
    if (form.workers.trim() === "" || !Number.isInteger(n)) return { ok: false, field: "max_workers" };
    maxWorkers = n;
  }
  let budgetUsd: number | null = null;
  if (form.budget.trim()) {
    const n = Number(form.budget);
    if (!Number.isFinite(n)) return { ok: false, field: "budget_usd" };
    budgetUsd = n;
  }
  const input: CreateFactoryInput = {
    repository_id: form.repositoryId,
    name: form.name.trim(),
    goal: form.goal.trim(),
    recipe: form.recipe,
    max_workers: maxWorkers,
    budget_usd: budgetUsd,
    permissions: form.permissions,
    tasks: toNewTasks(keptTasks(form.tasks)).map((task) => withKnownRoles(task, form.recipe)),
    delivery_mode: form.deliveryMode,
  };
  if (form.deliveryMode === "integration_branch") {
    input.integration_branch = form.integrationBranch.trim() || null;
  }
  if (form.sourceChatSessionId) input.source_chat_session_id = form.sourceChatSessionId;
  if (form.proposalId) input.proposal_id = form.proposalId;
  if (!start) input.start = false;
  return { ok: true, input };
}

/** The step a core issue's field belongs to. */
export function stepOfField(field: string): SetupStep {
  if (field.startsWith("tasks")) return "plan";
  if (
    field === "max_workers" ||
    field === "budget_usd" ||
    field === "integration_branch" ||
    field === "delivery_mode" ||
    field.startsWith("recipe")
  ) {
    return "guardrails";
  }
  return "goal";
}

export function issuesForStep(issues: readonly SetupIssue[], step: SetupStep): SetupIssue[] {
  return issues.filter((i) => stepOfField(i.field) === step);
}

/** The first step at or before `upTo` that has an issue, if any. */
export function firstBlockedStep(issues: readonly SetupIssue[], upTo: SetupStep): SetupStep | null {
  const last = SETUP_STEPS.indexOf(upTo);
  return SETUP_STEPS.slice(0, last + 1).find((s) => issuesForStep(issues, s).length > 0) ?? null;
}

export type AskBefore = "merging" | "mark_ready" | "risky";

/** What the lead still asks about, from the standing permissions. Risky tasks always ask. */
export function askBefore(permissions: FactoryPermissions): AskBefore[] {
  const out: AskBefore[] = [];
  if (!permissions.merge_after_approval) out.push("merging");
  if (!permissions.mark_ready) out.push("mark_ready");
  out.push("risky");
  return out;
}

export type AskBeforeKey =
  | "plan.ask_merging"
  | "plan.ask_merging_integration"
  | "plan.ask_mark_ready"
  | "plan.ask_mark_ready_integration"
  | "plan.ask_risky";

/** Translation key under `factoryStart` for an `askBefore` item. */
export function askBeforeKey(ask: AskBefore, deliveryMode: DeliveryMode = "per_task_pr"): AskBeforeKey {
  if (deliveryMode === "integration_branch") {
    if (ask === "merging") return "plan.ask_merging_integration";
    if (ask === "mark_ready") return "plan.ask_mark_ready_integration";
  }
  return `plan.ask_${ask}`;
}

/** "$45": whole dollars, for an estimate range. */
export function wholeUsd(usd: number, locale: string): string {
  try {
    return new Intl.NumberFormat(locale, {
      style: "currency",
      currency: "USD",
      maximumFractionDigits: 0,
    }).format(usd);
  } catch {
    return `$${Math.round(usd)}`;
  }
}
