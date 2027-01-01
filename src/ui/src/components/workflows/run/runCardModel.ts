// What the chat card of a workflow says, from the run alone.
import type { TFunction } from "i18next";
import type { WorkflowRunDetail, WorkflowStepStatus } from "../../../types/workflowRuns";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { stepTitle } from "../../../utils/readableName";
import { revealHidden } from "../../../utils/revealInvisible";
import type { IconName } from "../../ui/glyphs.generated";
import { describeStep, readWorkflow, topology } from "../map";
import { commandProblem, commandVisit, failedText, isCommandStep } from "./commandText";
import { progressText } from "./pullRequestText";
import type { RunWords } from "./runModel";
import type { RunPhase } from "./runStateText";

export interface CardStep {
  id: string;
  name: string;
  icon: IconName;
  status: WorkflowStepStatus;
}

/** The usual path of the run's own copy of the workflow, with where it got. */
export function cardSteps(
  t: TFunction<"workflowMap">,
  definition: WorkflowDefinition,
  run: Pick<WorkflowRunDetail, "steps">,
): CardStep[] {
  const model = readWorkflow(definition);
  return topology(model).main.flatMap((node) => {
    if (!node.step || node.step.kind === "end") return [];
    const { id } = node.step;
    const { icon, title } = describeStep(t, model, node);
    const status = run.steps.find((s) => s.step === id)?.status ?? "not_reached";
    return [{ id, name: revealHidden(title), icon, status }];
  });
}

export function stepName(definition: WorkflowDefinition, id: string): string {
  const step = definition.steps[id];
  return revealHidden(step ? stepTitle(id, step) : id);
}

/** The visit the run waits at, when it waits at a gate or a question. */
export function currentVisit(run: Pick<WorkflowRunDetail, "history" | "current_step">) {
  return [...run.history].reverse().find((v) => v.step === run.current_step);
}

/** One sentence on how things stand. */
export function runSentence(
  words: RunWords,
  run: WorkflowRunDetail,
  definition: WorkflowDefinition,
  phase: RunPhase,
): string {
  const t = words.tw;
  const step = run.current_step === null ? "" : stepName(definition, run.current_step);
  const command = run.current_step !== null && isCommandStep(definition, run.current_step);
  switch (phase) {
    case "starting":
      return t("card.starting");
    case "waiting":
      return t("card.waiting", { step });
    case "working": {
      const pushing = currentVisit(run)?.pull_request;
      if (pushing) return words.t("command.at_step", { step, what: progressText(words, pushing) });
      const rounds = run.steps.find((s) => s.step === run.current_step)?.rounds;
      const now = command ? words.t("command.running_step", { step }) : t("card.working", { step });
      const round = rounds && rounds.used > 0 ? t("card.round", { round: rounds.used, max: rounds.limit }) : null;
      // The command that just failed is why this step is at work.
      const before = run.history[run.history.length - 2];
      const failed = before ? failedText(words, stepName(definition, before.step), before.command) : null;
      return [failed, now, round].filter(Boolean).join(" ");
    }
    case "needs_you": {
      const why = run.question?.problem?.why;
      const problem = commandProblem(words, definition, run, run.question?.problem);
      if (problem) return words.t("command.at_step", { step, what: problem.what });
      const failed =
        why && command ? failedText(words, step, commandVisit(run, run.current_step!)?.command) : null;
      if (failed) return `${failed} ${words.t("command.decide")}`;
      if (why === "agents_failed") return t("card.agents_failed", { step });
      if (why === "commit_kept_moving") return t("card.commit_moved", { step });
      if (why === "choice_failed") {
        const reason = revealHidden(run.question?.problem?.reason ?? "");
        return t("card.choice_failed", { step, reason });
      }
      if (why) return t("card.needs_decision", { step });
      return t("card.needs_answer", { step });
    }
    case "done":
      return run.answers.length > 0
        ? `${t("card.finished")} ${t("card.asked", { count: run.answers.length })}`
        : t("card.finished");
    case "stopped":
      return t("card.stopped");
    case "failed":
      return run.error
        ? t("card.failed_because", { reason: revealHidden(run.error) })
        : t("card.failed");
  }
}
