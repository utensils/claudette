// Where everything a step can come to leads, in words. Follows `leave`,
// `failed` and `give_up` in `src/workflow/engine.rs`.
import type { TFunction } from "i18next";
import { ASK_OWNER, nameOf, resultName, type ModelStep, type WorkflowModel } from "../map";
import { revealHidden } from "../../../utils/revealInvisible";
import { retriesOf } from "./pageModel";

export interface NextRow {
  key: string;
  result: string;
  then: string;
}

export function nextRows(
  t: TFunction<"workflows">,
  tMap: TFunction<"workflowMap">,
  definition: unknown,
  model: WorkflowModel,
  step: ModelStep,
): NextRow[] {
  const target = (to: string) => {
    if (to === ASK_OWNER) return t("panel.asks_you");
    const next = model.steps.get(to);
    return next ? (next.title ?? nameOf(to)) : t("panel.missing_step", { step: revealHidden(to) });
  };
  const rows: NextRow[] = step.routes.map((route, i) => ({
    key: `route:${i}`,
    result: resultName(tMap, route.outcome),
    then: target(route.to),
  }));
  const handled = new Set(step.routes.map((r) => r.outcome));
  // A result with no route of its own is a failure.
  for (const outcome of step.outcomes ?? []) {
    if (!handled.has(outcome)) {
      rows.push({ key: `left:${outcome}`, result: resultName(tMap, outcome), then: target(model.failTarget) });
    }
  }
  // Source control's results are not fixed: any other one is a failure too.
  if (step.kind === "scm") {
    rows.push({ key: "other", result: t("panel.any_other"), then: target(model.failTarget) });
  }
  // The same question would get the same answer, so a failed choice is not retried.
  if (step.kind === "agents" && step.chooser) {
    rows.push({ key: "no-choice", result: t("panel.no_choice"), then: target(model.failTarget) });
  }
  // A gate waits for as long as it takes, so it has no failure.
  if (step.kind === "agents" || step.kind === "command" || step.kind === "scm") {
    const retries = retriesOf(definition);
    const then = target(model.failTarget);
    rows.push({
      key: "no-answer",
      result: t("panel.no_answer"),
      then: retries > 0 ? t("panel.retry_then", { count: retries, then }) : then,
    });
  }
  return rows;
}
