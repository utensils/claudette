/** The words for what a workflow's command did, shared by the run page and the
 *  chat card. */
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import type {
  WorkflowRunDetail,
  WorkflowRunProblem,
  WorkflowStepVisit,
  WorkflowVisitCommand,
} from "../../../types/workflowRuns";
import { formatElapsedCompact } from "../../../utils/format";
import { revealHidden } from "../../../utils/revealInvisible";
import { noPullRequest } from "./pullRequestText";
import type { RunWords } from "./runModel";

/** How many changed files are named before the rest are counted. */
export const SHOWN_FILES = 8;

export interface CommandProblem {
  /** One sentence on what happened. */
  what: string;
  /** What else it left changed, whatever the reason. */
  also: string[];
  /** What each answer will do. */
  next: string;
  /** Changed files to name, and how many more there are. */
  files: string[];
  more: number;
  /** What the system said, where that is all there is to go on. */
  error: string | null;
}

export const isCommandStep = (definition: WorkflowDefinition | undefined, step: string) =>
  definition?.steps[step]?.type === "command";

/** The newest time the run was at the command of `step`, before the visit
 *  `before` where given. Its result can be null: then none was kept. */
export function commandVisit(
  run: Pick<WorkflowRunDetail, "history">,
  step: string,
  before = Infinity,
): WorkflowStepVisit | undefined {
  return [...run.history].reverse().find((v) => v.kind === "step" && v.step === step && v.visit < before);
}

/** The code in a problem's reason. */
function codeOf(reason: string): string {
  if (reason.startsWith("no_result:")) return reason.slice("no_result:".length).trim();
  if (reason === "workspace_not_trusted") return "not_trusted";
  if (reason === "interrupted: may_still_run") return "may_still_run";
  if (reason.startsWith("still_running:")) return "bot_may_still_run";
  return reason;
}

/** Why there is no result, and what the answers do about it. */
export function noResult(words: RunWords, code: string, command: WorkflowVisitCommand | null): CommandProblem {
  const { t, tw } = words;
  const answers = { retry: tw("answers.retry"), stop: tw("answers.stop") };
  // The details are about this code only when the result says the same.
  const outcome = command?.outcome.type === "no_result" ? command.outcome.reason : null;
  const reason = outcome && (outcome.code === code || (code === "may_still_run" && outcome.code === "interrupted")) ? outcome : null;
  const files = command?.changed_files;
  const named = files?.files.slice(0, SHOWN_FILES).map(revealHidden) ?? [];
  const branch = (name: string | null) => (name === null ? t("command.no_branch") : revealHidden(name));
  let next = t("command.next.usual", answers);
  let error: string | null = null;
  let what: string;
  switch (code) {
    case "not_trusted":
      what = t((command?.duration_ms ?? 0) > 0 ? "command.why.trust_taken_back" : "command.why.not_trusted");
      next = t("command.next.not_trusted", answers);
      break;
    case "program_not_found":
      what =
        reason?.code === "program_not_found"
          ? t("command.why.program_not_found", { program: revealHidden(reason.program) })
          : t("command.why.could_not_start");
      break;
    case "could_not_start":
      what = t("command.why.could_not_start");
      if (reason?.code === "could_not_start") error = revealHidden(reason.error);
      break;
    case "signal":
      what =
        reason?.code === "signal"
          ? t("command.why.signal", { signal: reason.signal })
          : t("command.why.stopped");
      break;
    case "timed_out":
      what =
        reason?.code === "timed_out"
          ? t("command.why.timed_out", { time: formatElapsedCompact(reason.after_seconds) })
          : t("command.why.out_of_time");
      break;
    case "stopped":
      what = t("command.why.stopped");
      break;
    case "unknown":
      what = t("command.why.unknown");
      if (reason?.code === "unknown") error = revealHidden(reason.error);
      break;
    case "changed_files":
      what = t("command.why.changed_files");
      next = t("command.next.changed_files", answers);
      break;
    case "changed_branch": {
      const change = command?.changed_branch;
      what = change
        ? t("command.why.changed_branch", { from: branch(change.from), to: branch(change.to) })
        : t("command.why.changed_branch_unnamed");
      next = t("command.next.changed_branch", answers);
      break;
    }
    case "command_changed":
      what = t("command.why.command_changed");
      break;
    case "interrupted":
      what = t("command.why.interrupted");
      next = t("command.next.interrupted", answers);
      break;
    case "may_still_run":
      what = t("command.why.may_still_run");
      next = t("command.next.may_still_run", answers);
      break;
    case "bot_may_still_run":
      what = t("command.why.bot_may_still_run");
      next = t("command.next.may_still_run", answers);
      break;
    default:
      what = t("command.why.other", { code: revealHidden(code) });
  }
  const also: string[] = [];
  const moved = command?.changed_branch;
  if (moved && code !== "changed_branch") {
    also.push(t("command.also_branch", { from: branch(moved.from), to: branch(moved.to) }));
  }
  if (files && code !== "changed_files") also.push(t("command.also_files"));
  return { what, also, next, files: named, more: files ? Math.max(0, files.count - named.length) : 0, error };
}

/** Why the run asks, when a command or a pull request is the reason it could
 *  not go on. Null for every other question. */
export function commandProblem(
  words: RunWords,
  definition: WorkflowDefinition | undefined,
  run: Pick<WorkflowRunDetail, "history">,
  problem: WorkflowRunProblem | null | undefined,
  before?: number,
): CommandProblem | null {
  if (problem?.why !== "action_failed") return null;
  const reason = problem.reason ?? "";
  if (reason.startsWith("no_pull_request:")) {
    const visit = commandVisit(run, problem.step, before) ?? null;
    return noPullRequest(words, run, reason.slice("no_pull_request:".length).trim(), visit);
  }
  // "interrupted" is also what a step of bots says.
  const ofCommand =
    reason.startsWith("no_result:") || reason === "command_changed" || isCommandStep(definition, problem.step);
  if (!ofCommand) return null;
  const code = codeOf(reason);
  const why = noResult(words, code, commandVisit(run, problem.step, before)?.command ?? null);
  // The process to end is all there is to go on.
  return code === "bot_may_still_run" ? { ...why, error: revealHidden(reason.slice("still_running:".length).trim()) } : why;
}

/** "failed with exit code 2", for a command that did. */
export function failedText(words: RunWords, step: string, command: WorkflowVisitCommand | null | undefined): string | null {
  return command?.outcome.type === "failed"
    ? words.t("command.failed_step", { step, code: command.outcome.exit_code })
    : null;
}
