/** The one line that says what a run does now. */
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import type { WorkflowRunDetail } from "../../../types/workflowRuns";
import { commandProblem } from "./commandText";
import { progressText } from "./pullRequestText";
import { endText, pushNote, problemText, roundText, stepTitle, type RunWords } from "./runModel";
import { runPhase, runPhaseName, type RunPhase } from "./runStateText";

export interface StatusLine {
  phase: RunPhase;
  headline: string;
  detail: string;
}

export interface StatusContext {
  /** The run's workspace sleeps. */
  sleeping: boolean;
  /** A bot at work waits for the owner's answer in its own chat. */
  asking: string | null;
  /** What a run that waits for the workspace waits for, in words. */
  waitingFor: string;
  nameOf: (handle: string) => string;
}

export function statusLine(
  words: RunWords,
  run: WorkflowRunDetail,
  definition: WorkflowDefinition | undefined,
  context: StatusContext,
): StatusLine {
  const { t } = words;
  const phase = runPhase(run);
  const name = runPhaseName(t, phase);
  const join = (...parts: (string | null)[]) => parts.filter(Boolean).join(" ");
  const step = run.current_step;
  const now = run.steps.find((s) => s.step === step);
  const round = roundText(t, now);
  switch (phase) {
    case "needs_you": {
      const gate = step !== null && definition?.steps[step]?.type === "gate";
      const headline =
        gate && step
          ? stepTitle(definition, step)
          : run.question?.problem
            ? (commandProblem(words, definition, run, run.question.problem)?.what ??
              problemText(t, run.question.problem, context.nameOf))
            : step
              ? stepTitle(definition, step)
              : name;
      return { phase, headline, detail: join(name + ".", context.sleeping ? t("asleep") : null) };
    }
    case "working":
    case "waiting": {
      const headline = step ? stepTitle(definition, step) : name;
      if (context.asking !== null) {
        return { phase: "needs_you", headline: t("bot_asks", { name: context.asking }), detail: headline };
      }
      // While it pushes, that says more than whether it may.
      const pushing = run.history[run.history.length - 1]?.pull_request;
      if (phase === "working" && pushing) return { phase, headline, detail: progressText(words, pushing) };
      return {
        phase,
        headline,
        detail: join(phase === "waiting" ? context.waitingFor : round && `${round}.`, pushNote(t, run.asks_before_push)),
      };
    }
    case "starting":
      return { phase, headline: name, detail: context.sleeping ? t("asleep_plain") : "" };
    default:
      return { phase, headline: name, detail: endText(t, run, definition) };
  }
}
