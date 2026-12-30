/** Reads a workflow definition from unknown input, so a definition the UI
 *  could not parse still lists what it can. Mirrors `src/workflow/format.rs`.
 *  Step ids are arbitrary strings: they are only ever Map keys, never object
 *  keys. */

import { revealHidden } from "../../../utils/revealInvisible";

export const ASK_OWNER = "ask_owner";

export type StepKind = "agents" | "gate" | "command" | "scm" | "end" | "unknown";

/** One place a step can lead. `outcome` is null past the round limit. */
export interface Route {
  outcome: string | null;
  to: string;
}

export interface ModelStep {
  id: string;
  kind: StepKind;
  title: string | null;
  /** Best result first. */
  routes: Route[];
  /** The results this kind of step can have, or null when its type does not
   *  fix them. Mirrors `Step::outcomes` in `format.rs`. */
  outcomes: readonly string[] | null;
  agents: string[];
  /** The plugin in `choose: "lua:<plugin>"`. */
  chooser: string | null;
  writes: boolean;
  run: string[];
  action: string | null;
  needsApproval: boolean;
  stage: string | null;
  maxRounds: number | null;
}

export interface WorkflowModel {
  id: string | null;
  title: string | null;
  start: string;
  /** `defaults.failed.then`: where a step that produces no result goes. */
  failTarget: string;
  steps: Map<string, ModelStep>;
  /** A step, or `steps` itself, could not be read in full. */
  malformed: boolean;
}

type Obj = Record<string, unknown>;

const isObject = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);
const text = (v: unknown): string | null => (typeof v === "string" && v.trim() ? v : null);
/** Text that is only shown, never looked up by. */
const shown = (v: unknown): string | null => {
  const found = text(v);
  return found === null ? null : revealHidden(found);
};
const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x) => typeof x === "string") : []);

const KINDS: readonly StepKind[] = ["agents", "gate", "command", "scm", "end"];

const REPORT_OUTCOMES = new Map([
  ["findings", ["clean", "blocking"]],
  ["worker", ["completed", "needs_decision", "blocked"]],
  ["plan", ["ready"]],
  ["text", ["answered"]],
]);

/** Results that turn back or give up, so they rank after any other. */
const SETBACKS = ["request_changes", "revise", "reject", "fail", "failed", "blocking", "blocked", "stop"];

function rank(preferred: readonly string[], outcomes: string[]): string[] {
  const score = (o: string) => {
    const best = preferred.indexOf(o);
    if (best >= 0) return best;
    const bad = SETBACKS.indexOf(o);
    return bad >= 0 ? 200 + bad : 100;
  };
  return [...outcomes].sort((a, b) => score(a) - score(b) || (a < b ? -1 : a > b ? 1 : 0));
}

function possibleOutcomes(kind: StepKind, step: Obj): readonly string[] | null {
  if (kind === "command") return ["passed", "failed"];
  if (kind !== "agents") return null;
  const report = text(step.report) ?? (step.access === "write" ? "worker" : "text");
  return REPORT_OUTCOMES.get(report) ?? null;
}

/** Left out, or a value `is` accepts. */
const optional = (v: unknown, is: (v: unknown) => boolean) => v === undefined || v === null || is(v);
const isName = (v: unknown) => typeof v === "string";

function readStep(id: string, raw: unknown): { step: ModelStep; ok: boolean } {
  const obj = isObject(raw) ? raw : {};
  const kind = KINDS.find((k) => k === obj.type) ?? "unknown";
  let ok = isObject(raw) && kind !== "unknown";
  const on = new Map<string, string>();
  if (kind !== "end" && obj.on !== undefined) {
    if (!isObject(obj.on)) ok = false;
    else {
      for (const [outcome, to] of Object.entries(obj.on)) {
        if (typeof to === "string") on.set(outcome, to);
        else ok = false;
      }
    }
  }
  const outcomes = possibleOutcomes(kind, obj);
  if (kind === "agents") {
    ok &&= optional(obj.report, (v) => typeof v === "string" && REPORT_OUTCOMES.has(v));
    ok &&= optional(obj.max_rounds, (v) => typeof v === "number") && optional(obj.exhausted, isName);
  }
  const preferred = kind === "gate" ? ["approve", "accept"] : (outcomes ?? []);
  const routes: Route[] = rank(preferred, [...on.keys()]).map((outcome) => ({
    outcome,
    to: on.get(outcome)!,
  }));
  const maxRounds = kind === "agents" && typeof obj.max_rounds === "number" ? obj.max_rounds : null;
  const exhausted = kind === "agents" ? text(obj.exhausted) : null;
  if (maxRounds !== null || exhausted !== null) {
    routes.push({ outcome: null, to: exhausted ?? ASK_OWNER });
  }
  const choose = text(obj.choose);
  return {
    ok,
    step: {
      id,
      kind,
      title: shown(obj.title),
      routes,
      outcomes,
      agents: strings(obj.use),
      chooser: choose ? revealHidden(choose.replace(/^lua:/, "")) : null,
      writes: kind === "agents" && obj.access === "write",
      // Quoted as the import preview quotes them: where one ends can be seen.
      run: strings(obj.run).map((arg) => revealHidden(JSON.stringify(arg))),
      action: shown(obj.action),
      needsApproval: (kind === "command" || kind === "scm") && obj.needs_approval !== false,
      stage: text(obj.stage),
      maxRounds,
    },
  };
}

export function readWorkflow(definition: unknown): WorkflowModel {
  const def = isObject(definition) ? definition : {};
  const steps = new Map<string, ModelStep>();
  let malformed = !isObject(def.steps);
  if (isObject(def.steps)) {
    for (const [id, raw] of Object.entries(def.steps)) {
      const { step, ok } = readStep(id, raw);
      steps.set(id, step);
      if (!ok) malformed = true;
    }
  }
  const failed = isObject(def.defaults) && isObject(def.defaults.failed) ? def.defaults.failed.then : null;
  if (!optional(failed, isName)) malformed = true;
  return {
    id: text(def.id),
    title: shown(def.title),
    start: typeof def.start === "string" ? def.start : "",
    failTarget: text(failed) ?? ASK_OWNER,
    steps,
    malformed,
  };
}
