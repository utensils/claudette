/** Which steps go in which column and what joins them. Depends only on the
 *  graph, so the component can measure texts before anything is placed. */
import { ASK_OWNER, type ModelStep, type WorkflowModel } from "./model";

export const MAX_STEPS = 60;
export const MAX_ROUTES = 200;

/** Node keys are tagged, so no step id can collide with the built-in gate. */
export const stepKey = (id: string) => `s:${id}`;
export const ASK_KEY = "a:";

export interface MapNode {
  key: string;
  /** Null for the built-in `ask_owner` gate. */
  step: ModelStep | null;
}

export interface Link {
  id: string;
  from: string;
  to: string;
  /** Null stands for the round limit. */
  outcomes: (string | null)[];
}

export type TopologyProblem = "no_start" | "malformed" | "too_busy";

export interface Topology {
  main: MapNode[];
  side: MapNode[];
  /** Steps nothing leads to. */
  lost: MapNode[];
  links: Link[];
  /** Why there can be no map. The columns still give a reading order. */
  problem: TopologyProblem | null;
}

/** Steps from which a step matching `goal` can be reached by results, never
 *  passing through `blocked`. */
function reaching(model: WorkflowModel, blocked: Set<string>, goal: (s: ModelStep) => boolean): Set<string> {
  const into = new Map<string, string[]>();
  for (const step of model.steps.values()) {
    for (const { outcome, to } of step.routes) {
      if (outcome === null) continue;
      const list = into.get(to);
      if (list) list.push(step.id);
      else into.set(to, [step.id]);
    }
  }
  const found = new Set<string>();
  for (const step of model.steps.values()) {
    if (goal(step) && !blocked.has(step.id)) found.add(step.id);
  }
  for (const id of found) {
    for (const from of into.get(id) ?? []) if (!blocked.has(from)) found.add(from);
  }
  return found;
}

/** From the start, each step's best result that can still reach a "done" end
 *  without repeating a step. */
function mainPath(model: WorkflowModel): string[] {
  const path: string[] = [];
  const seen = new Set<string>();
  let current: string | undefined = model.start;
  while (current !== undefined) {
    const step: ModelStep | undefined = model.steps.get(current);
    if (!step) break;
    path.push(current);
    seen.add(current);
    const next = step.routes
      .filter((r) => r.outcome !== null && model.steps.has(r.to) && !seen.has(r.to))
      .map((r) => r.to);
    const done = reaching(model, seen, (s) => s.kind === "end" && s.stage === "done");
    const ended = reaching(model, seen, (s) => s.kind === "end");
    current = next.find((id) => done.has(id)) ?? next.find((id) => ended.has(id)) ?? next[0];
  }
  return path;
}

const canFail = (step: ModelStep) => step.kind === "agents" || step.kind === "command" || step.kind === "scm";

function problemWith(model: WorkflowModel): TopologyProblem | null {
  if (!model.steps.has(model.start)) return "no_start";
  if (model.malformed) return "malformed";
  let routes = 0;
  for (const step of model.steps.values()) routes += step.routes.length;
  return model.steps.size > MAX_STEPS || routes > MAX_ROUTES ? "too_busy" : null;
}

export function topology(model: WorkflowModel): Topology {
  const problem = problemWith(model);
  const node = (key: string): MapNode => ({
    key,
    step: key === ASK_KEY ? null : model.steps.get(key.slice(2))!,
  });
  const keyOf = (to: string) => (to === ASK_OWNER ? ASK_KEY : model.steps.has(to) ? stepKey(to) : null);

  if (problem !== null) {
    const all = [...model.steps.keys()].map((id) => node(stepKey(id)));
    return { main: all, side: [], lost: [], links: [], problem };
  }

  const main = mainPath(model).map(stepKey);
  const placed = new Set(main);
  const queue = [...main];
  const side: string[] = [];
  const add = (key: string) => {
    if (placed.has(key)) return;
    placed.add(key);
    queue.push(key);
    side.push(key);
  };
  let next = 0;
  let failSeen = false;
  const walk = () => {
    for (; next < queue.length; next++) {
      const step = node(queue[next]).step;
      if (!step) continue;
      if (canFail(step)) failSeen = true;
      for (const route of step.routes) {
        const key = keyOf(route.to);
        if (key) add(key);
      }
    }
  };
  walk();
  // A step only a failure leads to is still led to.
  if (failSeen && model.steps.has(model.failTarget)) {
    add(stepKey(model.failTarget));
    walk();
  }

  const links = new Map<string, Link>();
  for (const from of [...main, ...side]) {
    for (const route of node(from).step?.routes ?? []) {
      const to = keyOf(route.to);
      if (!to) continue;
      const id = JSON.stringify([from, to]);
      const link = links.get(id);
      if (link) link.outcomes.push(route.outcome);
      else links.set(id, { id, from, to, outcomes: [route.outcome] });
    }
  }
  const lost = [...model.steps.keys()]
    .map(stepKey)
    .filter((key) => !placed.has(key))
    .sort();
  return {
    main: main.map(node),
    side: side.map(node),
    lost: lost.map(node),
    links: [...links.values()],
    problem,
  };
}
