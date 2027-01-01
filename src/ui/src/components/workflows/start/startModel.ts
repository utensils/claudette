// Pure helpers behind the start form.
import type { TFunction } from "i18next";
import type { ListedWorkflow, WorkflowDefinition } from "../../../types/workflowDefinitions";
import { revealHidden } from "../../../utils/revealInvisible";
import { readWorkflow } from "../map";
import { summaryOf } from "../page/pageModel";

/** Whether the workflow can be offered to start at all. */
export function startable(listed: ListedWorkflow): boolean {
  return (
    !!listed.definition && listed.issues.length === 0 && !!listed.shown_revision && !listed.shadowed_by
  );
}

const PLAIN = /^[A-Za-z0-9_@%+=:,./-]+$/;

/** A command as one line in which every argument's start and end can be seen.
 *  Nothing runs it through a shell: this is only how it reads. */
export function commandText(run: readonly string[]): string {
  return run
    .map((arg) => revealHidden(PLAIN.test(arg) ? arg : `'${arg.replaceAll("'", "'\\''")}'`))
    .join(" ");
}

/** Whether it can push and open a pull request before a person answered about
 *  the change: a step that needs no approval, reached without passing a gate
 *  that approves a commit. As `can_begin_unasked` in `src/workflow/graph.rs`. */
export function pushesUnasked(definition: WorkflowDefinition): boolean {
  const model = readWorkflow(definition);
  const open = [definition.start];
  const seen = new Set(open);
  for (let id = open.pop(); id !== undefined; id = open.pop()) {
    const step = definition.steps[id];
    if (!step) continue;
    if (step.type === "scm" && step.needs_approval === false) return true;
    if (step.type === "gate" && (step.requires != null || step.stage === "awaiting_approval")) continue;
    for (const { to } of model.steps.get(id)?.routes ?? []) {
      if (!seen.has(to)) {
        seen.add(to);
        open.push(to);
      }
    }
  }
  return false;
}

/** When the owner will be asked, and how often problems are fixed without them. */
export function askSentences(t: TFunction<"workflows">, definition: WorkflowDefinition): string {
  const model = readWorkflow(definition);
  const summary = summaryOf(model, null);
  const asks =
    summary.asks === "usual"
      ? t("summary.asks", { count: summary.gates })
      : t(`summary.asks_${summary.asks}`);
  const rounds = Math.max(0, ...[...model.steps.values()].map((s) => s.maxRounds ?? 0));
  const sentences = [`${asks}.`];
  if (rounds > 0) sentences.push(t("start.rounds", { count: rounds }));
  return sentences.join(" ");
}
