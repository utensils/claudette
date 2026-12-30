// Every change the editor makes to a definition: definition in, definition out.
// It works on the definition as written and only spreads what it does not
// change, so fields the editor never shows survive every edit.
import {
  ASK_OWNER_TARGET,
  type WorkflowDefinition,
  type WorkflowStep,
} from "../../../types/workflowDefinitions";

export type NewStepKind = "agents" | "gate" | "command" | "scm";

/** Where a result can be sent: a step, the owner, or an end made for it. */
export type Target = { step: string } | "ask_owner" | "new_done" | "new_stop";

/** `obj` with `key` set, in its place; `undefined` takes the key out. */
export function withKey<T extends object>(obj: T, key: string, value: unknown): T {
  if (value === undefined) {
    return Object.fromEntries(Object.entries(obj).filter(([k]) => k !== key)) as T;
  }
  return { ...obj, [key]: value };
}

export function stepOf(def: WorkflowDefinition, id: string): WorkflowStep | undefined {
  return Object.hasOwn(def.steps, id) ? def.steps[id] : undefined;
}

export function setStepKey(
  def: WorkflowDefinition,
  id: string,
  key: string,
  value: unknown,
): WorkflowDefinition {
  const step = stepOf(def, id);
  if (!step) return def;
  return { ...def, steps: { ...def.steps, [id]: withKey(step, key, value) } };
}

export function setFailed(
  def: WorkflowDefinition,
  key: "retry" | "then",
  value: number | string,
): WorkflowDefinition {
  const failed = def.defaults?.failed ?? { retry: 1, then: ASK_OWNER_TARGET };
  return { ...def, defaults: { ...def.defaults, failed: { ...failed, [key]: value } } };
}

const outcomesOf = (step: WorkflowStep): Record<string, string> =>
  step.type === "end" ? {} : (step.on ?? {});

/** An id that no step has, starting with `base`. */
export function freeId(def: WorkflowDefinition, base: string): string {
  let id = base;
  for (let n = 2; Object.hasOwn(def.steps, id) || id === ASK_OWNER_TARGET; n += 1) id = `${base}_${n}`;
  return id;
}

function withEnd(def: WorkflowDefinition, done: boolean, title: string) {
  const id = freeId(def, done ? "done" : "stopped");
  const end: WorkflowStep = { type: "end", title, stage: done ? "done" : "backlog" };
  return { def: { ...def, steps: { ...def.steps, [id]: end } }, id };
}

/** The target as written, adding the end it asks for. */
export function resolveTarget(
  def: WorkflowDefinition,
  target: Target,
  endTitle: string,
): { def: WorkflowDefinition; id: string } {
  if (target === "ask_owner") return { def, id: ASK_OWNER_TARGET };
  if (typeof target === "object") return { def, id: target.step };
  return withEnd(def, target === "new_done", endTitle);
}

/** Where `outcome` of step `id` leads; `null` takes the result out. */
export function setRoute(
  def: WorkflowDefinition,
  id: string,
  outcome: string,
  to: string | null,
): WorkflowDefinition {
  const step = stepOf(def, id);
  if (!step || step.type === "end") return def;
  return setStepKey(def, id, "on", withKey(outcomesOf(step), outcome, to ?? undefined));
}

/** A new step of `kind` that leads to `next`. A bot step starts with no bot, so
 *  that one has to be chosen. */
export function newStep(kind: NewStepKind, title: string, next: string): WorkflowStep {
  switch (kind) {
    case "agents":
      return {
        type: "agents",
        title,
        stage: "in_flight",
        use: [],
        access: "read",
        wait: "all",
        on: { answered: next },
      };
    case "gate":
      return { type: "gate", title, stage: "awaiting_approval", on: { approve: next } };
    case "command":
      return {
        type: "command",
        title,
        stage: "in_flight",
        run: ["make", "check"],
        needs_approval: false,
        on: { passed: next, failed: ASK_OWNER_TARGET },
      };
    case "scm":
      return {
        type: "scm",
        title,
        stage: "awaiting_approval",
        action: "create_pull_request",
        needs_approval: true,
        on: { created: next },
      };
  }
}

/** A result of a step, or (`null`) where it goes past its round limit. */
export interface Way {
  from: string;
  outcomes: readonly (string | null)[];
}

/** Put a step on a way between two steps: exactly those results now lead to
 *  it, and it leads where they led. */
export function insertOnWay(
  def: WorkflowDefinition,
  way: Way,
  kind: NewStepKind,
  title: string,
): { def: WorkflowDefinition; id: string } | null {
  const source = stepOf(def, way.from);
  if (!source || source.type === "end" || way.outcomes.length === 0) return null;
  const on = outcomesOf(source);
  const [first] = way.outcomes;
  const before =
    first === null
      ? ((source.type === "agents" ? source.exhausted : null) ?? ASK_OWNER_TARGET)
      : (Object.hasOwn(on, first) ? on[first] : undefined);
  if (before === undefined) return null;
  const id = freeId(def, `${kind}_step`);
  let next: WorkflowStep = source;
  for (const outcome of way.outcomes) {
    next =
      outcome === null
        ? withKey(next, "exhausted", id)
        : withKey(next, "on", { ...outcomesOf(next), [outcome]: id });
  }
  const steps = { ...def.steps, [way.from]: next, [id]: newStep(kind, title, before) };
  return { def: { ...def, steps }, id };
}

/** Put a step before the first one. */
export function insertAtStart(
  def: WorkflowDefinition,
  kind: NewStepKind,
  title: string,
): { def: WorkflowDefinition; id: string } {
  const id = freeId(def, `${kind}_step`);
  const next = Object.hasOwn(def.steps, def.start) ? def.start : ASK_OWNER_TARGET;
  return { def: { ...def, start: id, steps: { ...def.steps, [id]: newStep(kind, title, next) } }, id };
}

/** The one step that `id` leads on to, when there is just one. */
function onlyNext(def: WorkflowDefinition, id: string): string | null {
  const step = stepOf(def, id);
  if (!step) return null;
  const targets = Object.values(outcomesOf(step));
  if (step.type === "agents" && step.exhausted) targets.push(step.exhausted);
  const real = new Set(targets.filter((to) => to !== id && to !== ASK_OWNER_TARGET && stepOf(def, to)));
  return real.size === 1 ? [...real][0] : null;
}

/**
 * Take a step out and fix what referred to it. Where it led to just one other
 * step, what led to it now leads there. Otherwise those results and the start
 * keep naming it, which shows as a problem to fix. What an approval rests on is
 * never shortened here: that would weaken the gate without anyone saying so.
 */
export function deleteStep(def: WorkflowDefinition, id: string): WorkflowDefinition {
  if (!stepOf(def, id)) return def;
  const next = onlyNext(def, id);
  const to = (target: string) => (target === id && next ? next : target);
  const steps = Object.fromEntries(
    Object.entries(def.steps)
      .filter(([name]) => name !== id)
      .map(([name, step]) => {
        let out: WorkflowStep = step;
        if (out.type !== "end" && out.on && next) {
          out = withKey(out, "on", Object.fromEntries(Object.entries(out.on).map(([o, t]) => [o, to(t)])));
        }
        if (out.type === "agents") {
          // Left out, both are the safe choice: ask you, and start afresh.
          if (out.exhausted === id) out = withKey(out, "exhausted", next ?? undefined);
          if (out.type === "agents" && out.session === id) out = withKey(out, "session", undefined);
        }
        return [name, out];
      }),
  );
  let result: WorkflowDefinition = { ...def, start: to(def.start), steps };
  if (result.defaults?.failed?.then === id) result = setFailed(result, "then", ASK_OWNER_TARGET);
  return result;
}

/** The steps with a result, limit, session or approval that names `id`. */
export function referrersOf(def: WorkflowDefinition, id: string): string[] {
  return Object.entries(def.steps)
    .filter(([name, step]) => name !== id && Object.values(outcomesOf(step)).includes(id))
    .map(([name]) => name);
}

/** The results a bot step can have, best first. Mirrors `Report::outcomes`. */
export function reportOutcomes(step: WorkflowStep): readonly string[] {
  if (step.type !== "agents") return [];
  switch (step.report ?? (step.access === "write" ? "worker" : "text")) {
    case "findings":
      return ["clean", "blocking"];
    case "worker":
      return ["completed", "needs_decision", "blocked"];
    case "plan":
      return ["ready"];
    case "text":
      return ["answered"];
    default:
      return [];
  }
}

/**
 * Change what a bot step may do or hands back. Its best result changes name
 * with that, so where it led is carried over. Any other result the step can no
 * longer have stays written, and shows as a problem.
 */
export function setStepWork(
  def: WorkflowDefinition,
  id: string,
  key: "access" | "report",
  value: string | undefined,
): WorkflowDefinition {
  const step = stepOf(def, id);
  if (step?.type !== "agents") return def;
  let next: WorkflowStep = withKey(step, key, value);
  if (key === "report" && next.type === "agents") {
    next = withKey(next, "combine", value === "findings" ? "findings" : undefined);
  }
  const [was] = reportOutcomes(step);
  const [now] = reportOutcomes(next);
  const on = outcomesOf(step);
  if (was && now && was !== now && Object.hasOwn(on, was) && !Object.hasOwn(on, now)) {
    const renamed = Object.fromEntries(Object.entries(on).map(([o, to]) => [o === was ? now : o, to]));
    next = withKey(next, "on", renamed);
  }
  return { ...def, steps: { ...def.steps, [id]: next } };
}
