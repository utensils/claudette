/** Reads a workflow definition from unknown input, so a definition the UI
 *  could not parse still lists what it can. Mirrors `src/workflow/format.rs`.
 *  Step ids are arbitrary strings: they are only ever Map keys, never object
 *  keys. */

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

function preferredOutcomes(kind: StepKind, step: Obj): readonly string[] {
  if (kind === "command") return ["passed", "failed"];
  if (kind === "gate") return ["approve", "accept"];
  if (kind !== "agents") return [];
  const report = text(step.report) ?? (step.access === "write" ? "worker" : "text");
  return REPORT_OUTCOMES.get(report) ?? [];
}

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
  const routes: Route[] = rank(preferredOutcomes(kind, obj), [...on.keys()]).map((outcome) => ({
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
      title: text(obj.title),
      routes,
      agents: strings(obj.use),
      chooser: choose ? choose.replace(/^lua:/, "") : null,
      writes: kind === "agents" && obj.access === "write",
      run: strings(obj.run),
      action: text(obj.action),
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
  return {
    id: text(def.id),
    title: text(def.title),
    start: typeof def.start === "string" ? def.start : "",
    failTarget: text(failed) ?? ASK_OWNER,
    steps,
    malformed,
  };
}
